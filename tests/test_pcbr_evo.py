#!/usr/bin/env python3
"""Unit and live integration tests for tools/pcbr_evo.py (successive halving + spatial crossover)."""
import copy
import json
import os
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "tools"))

import pcbr_evo  # noqa: E402


def _sq(x, y, h=0.3):
    return [[x - h, y - h], [x + h, y - h], [x + h, y + h], [x - h, y + h]]


def _make_model(ends, size=(14.0, 12.0)):
    pads, fps = [], []
    for i, (net, a, b) in enumerate(ends):
        for k, pt in enumerate((a, b)):
            ref = f"U{i}_{k}"
            pads.append({
                "ref": ref,
                "num": "1",
                "net": net,
                "pos": [pt[0], pt[1]],
                "layers": [0],
                "polys": [[[0], [_sq(pt[0], pt[1], 0.3)]]],
                "drill": None,
            })
            fps.append({"ref": ref, "pos": [pt[0], pt[1]], "side": "F"})
    return {
        "layers": ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"],
        "rules": {"clearance": 0.1, "edge_clearance": 0.2, "hole_to_hole": 0.25, "hole_clearance": 0.2},
        "outline": [[[0.0, 0.0], [size[0], 0.0], [size[0], size[1]], [0.0, size[1]]]],
        "pads": pads,
        "tracks": [],
        "vias": [],
        "zones": [],
        "fps": fps,
    }


def _make_spec(net_names, route_layers=(0, 3), max_iters=20, extra=None):
    sp = {
        "res": 0.05,
        "route_layers": list(route_layers),
        "layer_cost": [1.0] * len(route_layers),
        "clearance": 0.1,
        "quant": 0.008,
        "neck_len": 0.5,
        "via_d": 0.45,
        "via_drill": 0.25,
        "nets": [{"name": n, "width": 0.15} for n in net_names],
        "params": {
            "max_iters": max_iters,
            "time_limit_s": 30,
            "via_cost": 1.0,
            "bend45": 0.1,
            "bend90": 0.4,
            "pres0": 0.5,
            "pres_mult": 1.3,
            "hist": 1.0,
            "astar_w": 1.2,
            "threads": 2,
            "margin": 3.0,
            "seed": 1,
            "gr_iters": 15,
        },
    }
    if extra:
        sp.update(extra)
    return sp


class TestPcbrEvoUnit(unittest.TestCase):
    def test_parse_stages_and_portfolio(self):
        st = pcbr_evo.parse_stages("4:0.5, 12:0.5, 30:1.0")
        self.assertEqual(st, [(4, 0.5), (12, 0.5), (30, 1.0)])
        with self.assertRaises(ValueError):
            pcbr_evo.parse_stages("0:0.5")
        with self.assertRaises(ValueError):
            pcbr_evo.parse_stages("4:1.5")

        pf = pcbr_evo.make_portfolio({"seed": 7, "pres_mult": 1.3, "hist": 1.0, "astar_w": 1.2}, 6)
        self.assertEqual(len(pf), 6)
        self.assertEqual(len({c["seed"] for c in pf}), 6)
        self.assertEqual(pf[0]["seed"], 7)

    def test_scoring_orders_clean_before_conflicting(self):
        sol_clean = {
            "unrouted": 0,
            "length_mm": 15.0,
            "vias": 2,
            "nets": [{"name": "N1", "routed": True, "segments": [[0, 0, 0, 5, 0, 0.15]], "vias": [], "tvias": [], "conf": []}],
        }
        sol_conf = {
            "unrouted": 1,
            "length_mm": 10.0,
            "vias": 0,
            "nets": [{"name": "N1", "routed": False, "segments": [[0, 0, 0, 5, 0, 0.15]], "vias": [], "tvias": [], "conf": [[1, 2]]}],
        }
        self.assertLess(pcbr_evo.score_checkpoint(sol_clean), pcbr_evo.score_checkpoint(sol_conf))
        self.assertLess(pcbr_evo.score_final(sol_clean), pcbr_evo.score_final(sol_conf))

    def test_classify_spatial_cut_respects_diff_pair_atomicity(self):
        ends = [
            ("LP", (2.0, 2.0), (5.0, 2.0)),
            ("LN", (2.0, 3.0), (13.0, 3.0)),  # crosses x=10 -> drags LP into SEAM
            ("R1", (14.0, 4.0), (18.0, 4.0)),
            ("L1", (2.0, 6.0), (6.0, 6.0)),
        ]
        m = _make_model(ends, size=(20.0, 10.0))
        sp = _make_spec(["LP", "LN", "R1", "L1"], extra={"pairs": [{"p": "LP", "n": "LN", "width": 0.15, "gap": 0.15}]})
        sol_a = {
            "nets": [
                {"name": "LP", "routed": True, "segments": [[0, 2, 2, 5, 2, 0.15]], "vias": [], "tvias": []},
                {"name": "LN", "routed": True, "segments": [[0, 2, 3, 13, 3, 0.15]], "vias": [], "tvias": []},
                {"name": "L1", "routed": True, "segments": [[0, 2, 6, 6, 6, 0.15]], "vias": [], "tvias": []},
                {"name": "R1", "routed": False, "segments": [], "vias": [], "tvias": []},
            ]
        }
        sol_b = {
            "nets": [
                {"name": "LP", "routed": True, "segments": [[0, 2, 2, 5, 2, 0.15]], "vias": [], "tvias": []},
                {"name": "LN", "routed": True, "segments": [[0, 2, 3, 13, 3, 0.15]], "vias": [], "tvias": []},
                {"name": "L1", "routed": False, "segments": [], "vias": [], "tvias": []},
                {"name": "R1", "routed": True, "segments": [[0, 14, 4, 18, 4, 0.15]], "vias": [], "tvias": []},
            ]
        }
        cut = pcbr_evo.classify_spatial_cut(m, sp, sol_a, sol_b, "x", 10.0, seam_margin=1.0)
        self.assertEqual(cut["left_nets"], ["L1"])
        self.assertEqual(cut["right_nets"], ["R1"])
        self.assertEqual(cut["seam_nets"], ["LN", "LP"])
        self.assertEqual(cut["win_l"], "A")
        self.assertEqual(cut["win_r"], "B")
        self.assertTrue(cut["complementary"])

    def test_build_hybrid_demotes_cross_region_collision_to_seam(self):
        ends = [("L1", (2.0, 5.0), (8.0, 5.0)), ("R1", (12.0, 5.0), (18.0, 5.0))]
        m = _make_model(ends, size=(20.0, 10.0))
        sp = _make_spec(["L1", "R1"])
        # Suppose L1 and R1 both bulge near x=10.0 so they collide within clearance!
        sol_a = {
            "via": {"d": 0.45, "drill": 0.25},
            "nets": [
                {"name": "L1", "routed": True, "segments": [[0, 2.0, 5.0, 9.95, 5.0, 0.15]], "vias": [], "tvias": []},
                {"name": "R1", "routed": False, "segments": [], "vias": [], "tvias": []},
            ],
        }
        sol_b = {
            "via": {"d": 0.45, "drill": 0.25},
            "nets": [
                {"name": "L1", "routed": False, "segments": [], "vias": [], "tvias": []},
                {"name": "R1", "routed": True, "segments": [[0, 10.05, 5.0, 18.0, 5.0, 0.15]], "vias": [], "tvias": []},
            ],
        }
        cut_info = {
            "axis": "x",
            "coord": 10.0,
            "left_nets": ["L1"],
            "right_nets": ["R1"],
            "seam_nets": [],
            "win_l": "A",
            "win_r": "B",
            "complementary": True,
        }
        hybrid, seam, kl, kr, collided = pcbr_evo.build_hybrid_solution(m, sp, sol_a, sol_b, cut_info)
        self.assertEqual(collided, ["L1", "R1"])
        self.assertEqual(seam, ["L1", "R1"])
        self.assertEqual((kl, kr), (0, 0))
        self.assertEqual(hybrid["unrouted"], 2)


class TestPcbrEvoIntegration(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.pcbr_bin = pcbr_evo.default_pcbr_bin()
        if not os.path.isfile(cls.pcbr_bin):
            raise unittest.SkipTest(f"pcbr binary not built at {cls.pcbr_bin}")

    def test_successive_halving_prunes_and_solves_crossing_board(self):
        ends = [
            ("SIG_A", (2.0, 2.0), (12.0, 8.0)),
            ("SIG_B", (2.0, 8.0), (12.0, 2.0)),
            ("SIG_C", (2.0, 5.0), (12.0, 5.0)),
        ]
        m = _make_model(ends, size=(14.0, 10.0))
        sp = _make_spec(["SIG_A", "SIG_B", "SIG_C"], route_layers=(0, 3), max_iters=20)
        with tempfile.TemporaryDirectory(prefix="test_evo_sh_") as td:
            mp = os.path.join(td, "model.json")
            out_p = os.path.join(td, "best.json")
            with open(mp, "w") as f:
                json.dump(m, f)
            sol, rep = pcbr_evo.run_successive_halving(
                self.pcbr_bin, mp, sp, out_p, os.path.join(td, "work"),
                num_seeds=4, workers=2, threads=1, stages=[(3, 0.5), (16, 1.0)],
                enable_crossover=False,
            )
            self.assertEqual(len(rep["stages"]), 2)
            self.assertEqual(rep["stages"][0]["evaluated"], 4)
            self.assertEqual(rep["stages"][0]["kept"], 2)
            self.assertEqual(rep["stages"][1]["evaluated"], 2)
            self.assertGreater(rep["iter_savings_pct"], 0.0)
            self.assertEqual(sol["unrouted"], 0)
            self.assertTrue(os.path.isfile(out_p))

    def test_spatial_crossover_stitches_complementary_regions_and_solves_seam(self):
        # Two disjoint regions (Left x in [2,8], Right x in [14,20]) plus one seam net M0 crossing x=11.
        ends = [
            ("L1", (2.0, 2.0), (8.0, 6.0)),
            ("L2", (2.0, 6.0), (8.0, 2.0)),
            ("R1", (14.0, 2.0), (20.0, 6.0)),
            ("R2", (14.0, 6.0), (20.0, 2.0)),
            ("M0", (3.0, 9.0), (19.0, 9.0)),
        ]
        m = _make_model(ends, size=(22.0, 11.0))
        sp = _make_spec(["L1", "L2", "R1", "R2", "M0"], route_layers=(0, 3), max_iters=20)
        with tempfile.TemporaryDirectory(prefix="test_evo_xover_") as td:
            mp = os.path.join(td, "model.json")
            sp_p = os.path.join(td, "spec.json")
            full_p = os.path.join(td, "full.json")
            with open(mp, "w") as f:
                json.dump(m, f)
            with open(sp_p, "w") as f:
                json.dump(sp, f)
            # First get a legal reference solution so both regions have valid DRC-clean copper.
            base_sol, _ = pcbr_evo.run_pcbr_once(
                self.pcbr_bin, mp, sp, full_p, os.path.join(td, "base.log")
            )
            self.assertEqual(base_sol["unrouted"], 0)

            def drop_net(sol, target):
                s2 = copy.deepcopy(sol)
                for n in s2["nets"]:
                    if n["name"] == target:
                        n["routed"] = False
                        n["segments"] = []
                        n["vias"] = []
                        n["tvias"] = []
                s2["unrouted"] = 1
                s2["unrouted_nets"] = [target]
                return s2

            # Parent A solves Left cleanly but fails R1; Parent B solves Right cleanly but fails L1.
            pa_path = os.path.join(td, "parent_a.json")
            pb_path = os.path.join(td, "parent_b.json")
            child_path = os.path.join(td, "child.json")
            rep_path = os.path.join(td, "xover_report.json")
            with open(pa_path, "w") as f:
                json.dump(drop_net(base_sol, "R1"), f)
            with open(pb_path, "w") as f:
                json.dump(drop_net(base_sol, "L1"), f)

            rc = pcbr_evo.main([
                "crossover", mp, sp_p, pa_path, pb_path, child_path,
                "--pcbr", self.pcbr_bin, "--seam-margin", "1.0", "--threads", "2",
                "--work-dir", os.path.join(td, "xwork"), "--report", rep_path,
            ])
            self.assertEqual(rc, 0)
            with open(child_path) as f:
                child = json.load(f)
            with open(rep_path) as f:
                rep = json.load(f)
            self.assertTrue(rep["improved"], f"expected crossover improvement, got {rep}")
            self.assertEqual(rep["parent_a_score"][0], 1)
            self.assertEqual(rep["parent_b_score"][0], 1)
            self.assertEqual(child["unrouted"], 0)
            self.assertIn("M0", rep["winner"]["seam_nets"])
            self.assertGreaterEqual(rep["winner"]["kept_l"], 2)
            self.assertGreaterEqual(rep["winner"]["kept_r"], 2)


if __name__ == "__main__":
    unittest.main()
