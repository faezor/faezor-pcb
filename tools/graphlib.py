"""circuit_graph.json helpers — the ONE netlist source of truth.

build_pcb.py scripts must take pad nets from here instead of keeping their own
PADNETS dict; netaudit.py checks that schematic and PCB still agree with it.
Pure python (no pcbnew), importable on the host and inside the KiCad image
(bin/kicad puts this directory on PYTHONPATH as /workspace/wb).
"""
import json, os


def default_path():
    for p in (os.environ.get("PCB_WS", "/workspace") + "/run/state/circuit_graph.json",):
        if os.path.exists(p):
            return p
    raise FileNotFoundError("circuit_graph.json not found; pass a path")


def load(path=None):
    with open(path or default_path()) as f:
        return json.load(f)


def pad_nets(g):
    """{ref: {pin: net}} for real components (power/flag symbols dropped)."""
    out = {}
    for n in g["nets"]:
        for p in n["pins"]:
            ref, pin = p.split(".", 1)
            if ref.startswith("#"):
                continue
            prev = out.setdefault(ref, {}).get(pin)
            if prev and prev != n["name"]:
                raise ValueError(f"{ref}.{pin} is on two nets: {prev} and {n['name']}")
            out[ref][pin] = n["name"]
    return out


def net_names(g):
    return [n["name"] for n in g["nets"]
            if any(not p.startswith("#") for p in n["pins"])]


def components(g):
    return {c["ref"]: c for c in g["components"] if not c["ref"].startswith("#")}
