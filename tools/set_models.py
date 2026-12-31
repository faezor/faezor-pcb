#!/usr/bin/env python3
"""Set the 3D model of footprints by footprint name (or reference), on the text of a .kicad_pcb (every placed
footprint) or .kicad_mod files - no pcbnew involved, nothing else touched.

  python3 tools/set_models.py <models.yaml> <board.kicad_pcb | fp.kicad_mod>...      -> MODELS_OK <n> set

models.yaml, one entry per line (no PyYAML needed: KiCad's python may lack it):
  <footprint name>: <model path> [offset=x,y,z] [rotate=x,y,z] [scale=x,y,z]  # why
  ref <REF>: <model path> [offset=...] [rotate=...] [scale=...]               # one placed part (boards only)
KiCad variables like ${KIPRJMOD} / ${KICAD10_3DMODEL_DIR} are allowed in the path. offset (mm), rotate (degrees) and
scale are the values of KiCad's (model ...) node - the footprint's 3D-model settings - default 0,0,0 / 0,0,0 / 1,1,1
(older maps: the path alone). A `ref` entry wins over a footprint-name entry. An existing (model ...) of such a
footprint is replaced. tools/models3d.py applies the workbench's stand-ins (specs/models3d.yaml) together with a
board's own map and checks that every part has a model; tools/jlc3d.py writes `ref` entries for JLC's models.
"""
import re, sys

sys.path.insert(0, __import__("os").path.dirname(__import__("os").path.abspath(__file__)))
from pcbedit import nodes  # noqa: E402


XYZ = {"offset": (0.0, 0.0, 0.0), "rotate": (0.0, 0.0, 0.0), "scale": (1.0, 1.0, 1.0)}


def _num(v):
    """a number as KiCad writes it: up to 4 decimals, no trailing zeros, no -0"""
    s = f"{v:.4f}".rstrip("0").rstrip(".")
    return "0" if s in ("-0", "") else s


def model_node(path, indent, offset=None, rotate=None, scale=None):
    i, j = indent, indent + "\t"
    xyz = lambda v, d: " ".join(_num(float(c)) for c in (v if v is not None else d))  # noqa: E731
    return (f'{i}(model "{path}"\n{j}(offset (xyz {xyz(offset, XYZ["offset"])}))\n'
            f'{j}(scale (xyz {xyz(scale, XYZ["scale"])}))\n{j}(rotate (xyz {xyz(rotate, XYZ["rotate"])}))\n{i})\n')


def set_in(block, path, offset=None, rotate=None, scale=None):
    """the footprint block with its (model ...) children replaced by one for `path` (with KiCad's model offset in mm,
    rotation in degrees and scale; default none)"""
    for s, e, _ in sorted(nodes(block[1:], ["model"]), reverse=True):  # [1:]: not the block itself; from the end
        s, e = s + 1, e + 1
        ls = block.rfind("\n", 0, s) + 1
        le = e + 1 if block[e:e + 1] == "\n" else e
        block = block[:ls] + block[le:]
    m = re.search(r"\n(\s*)\(", block)  # the children's indent
    indent = m.group(1) if m else "\t\t"
    close = block.rstrip().rfind(")")  # the block's own closing paren
    ls = block.rfind("\n", 0, close) + 1
    return block[:ls] + model_node(path, indent, offset, rotate, scale) + block[ls:]


def add_in(block, path, offset=None, rotate=None, scale=None):
    """the footprint block with one more (model ...) child for `path`, after its own (a part shown with it: the
    cable and camera on a connector); an earlier one for the same path is replaced, so applying it again changes
    nothing"""
    for s, e, node in sorted(nodes(block[1:], ["model"]), reverse=True):
        if not node.startswith(f'(model "{path}"'):
            continue
        s, e = s + 1, e + 1
        ls = block.rfind("\n", 0, s) + 1
        le = e + 1 if block[e:e + 1] == "\n" else e
        block = block[:ls] + block[le:]
    m = re.search(r"\n(\s*)\(", block)
    indent = m.group(1) if m else "\t\t"
    close = block.rstrip().rfind(")")
    ls = block.rfind("\n", 0, close) + 1
    return block[:ls] + model_node(path, indent, offset, rotate, scale) + block[ls:]


def parse_value(v):
    """'<path> [offset=x,y,z] [rotate=x,y,z] [scale=x,y,z]' -> {"path", "offset", "rotate", "scale"} (None = KiCad's
    default); the options come after the path, so a path may hold spaces"""
    toks = v.split()
    opts = {}
    while toks and re.fullmatch(r"(offset|rotate|scale)=[-+0-9.eE]+,[-+0-9.eE]+,[-+0-9.eE]+", toks[-1]):
        k, _, xyz = toks.pop().partition("=")
        opts[k] = tuple(float(c) for c in xyz.split(","))
    return {"path": " ".join(toks), "offset": opts.get("offset"), "rotate": opts.get("rotate"),
            "scale": opts.get("scale")}


def load_entries(path):
    """{key: {"path", "offset", "rotate", "scale", "note"}} - key: a footprint name, or "ref <REF>" for one part"""
    out = {}
    for line in open(path):
        body, _, note = line.partition("#")
        body = body.strip()
        if ":" not in body:
            continue
        k, v = body.split(":", 1)
        k = " ".join(k.split())
        e = parse_value(v.strip())
        if e["path"]:
            out[k] = dict(e, note=note.strip())
    return out


def load_map(path):
    """{footprint name: model path} (the paths only; load_entries has the offsets and rotations)"""
    return {k: e["path"] for k, e in load_entries(path).items()}


def entry_for(entries, ref, name):
    """the entry for a placed part: its `ref <REF>` entry, else its footprint name's, else None"""
    return entries.get(f"ref {ref}") or entries.get(name)


def main():
    entries = load_entries(sys.argv[1])
    n = 0
    for path in sys.argv[2:]:
        txt = open(path).read()
        out, last = [], 0
        for s, e, block in nodes(txt, ["footprint"]):
            m = re.match(r'\(footprint "(?:[^":]*:)?([^"]+)"', block)
            name = m.group(1) if m else None
            r = re.search(r'\(property "Reference" "([^"]*)"', block)
            ent = entry_for(entries, r.group(1) if r else None, name)
            if ent:
                out.append(txt[last:s])
                out.append(set_in(block, ent["path"], ent["offset"], ent["rotate"], ent["scale"]))
                last = e
                n += 1
        out.append(txt[last:])
        open(path, "w").write("".join(out))
    print(f"MODELS_OK {n} footprints set")


if __name__ == "__main__":
    main()
