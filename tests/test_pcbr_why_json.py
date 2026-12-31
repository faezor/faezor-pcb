#!/usr/bin/env python3
"""Unit test for tools/pcbr_why.py --json structured bottleneck export."""
import json
import os
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "tools"))

import pcbr_why  # noqa: E402


class TestPcbrWhyJson(unittest.TestCase):
    def test_json_export_populates_hot_boxes_and_blocking_components(self):
        log_text = (
            "[   1.20s] WHY HOT (4, 4)-(6, 6) mm routing layer 0: 18 of 20 cells in conflict, 2 nets [\"SIG_A\", \"SIG_B\"]\n"
            "[   1.25s] WHY SIG_B CONTESTED with [\"SIG_A\"]: 18 cells in (4, 4)-(6, 6) mm, routing layers [0]\n"
            "[   1.30s] negotiation end: 18 conflicts\n"
        )
        model = {
            "pads": [
                {"ref": "R1", "num": "1", "net": "SIG_A", "pos": [5.0, 5.0]},
                {"ref": "R1", "num": "2", "net": "SIG_B", "pos": [5.5, 5.0]},
                {"ref": "U1", "num": "1", "net": "SIG_C", "pos": [15.0, 15.0]},
            ],
            "fps": [
                {"ref": "R1", "pos": [5.25, 5.0], "side": "F"},
                {"ref": "U1", "pos": [15.0, 15.0], "side": "F"},
            ],
        }
        sol = {
            "nets": [
                {"name": "SIG_A", "routed": True, "conf": []},
                {"name": "SIG_B", "routed": False, "islands": 2, "conf": [[0, 5.0, 5.0], [0, 5.2, 5.1]]},
            ]
        }
        with tempfile.TemporaryDirectory() as td:
            lp = os.path.join(td, "run.log")
            mp = os.path.join(td, "model.json")
            sp = os.path.join(td, "sol.json")
            jp = os.path.join(td, "why.json")
            with open(lp, "w") as f:
                f.write(log_text)
            with open(mp, "w") as f:
                json.dump(model, f)
            with open(sp, "w") as f:
                json.dump(sol, f)
            rc = pcbr_why.main([lp, "--solution", sp, "--model", mp, "--json", jp])
            self.assertEqual(rc, 0)
            with open(jp) as f:
                out = json.load(f)
            self.assertEqual(out["unrouted_count"], 1)
            self.assertGreaterEqual(len(out["hot_boxes"]), 2)
            refs = [c["ref"] for c in out["blocking_components"]]
            self.assertEqual(refs, ["R1"])
            self.assertEqual(out["blocking_components"][0]["pad_count"], 2)


if __name__ == "__main__":
    unittest.main()
