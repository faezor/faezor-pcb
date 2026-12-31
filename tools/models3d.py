#!/usr/bin/env python3
"""3D models of a board's parts: stand-ins where KiCad's library names a model it never shipped, and a check that
every part has one (docs/AGENT_GUIDE.md section 6: every body gets a model).

  models3d.py apply [board.kicad_pcb]   set the stand-ins of specs/models3d.yaml (workbench-wide; only where the
                                        footprint's own model file is missing) and run/models3d.yaml (the board's
                                        own; always, it wins; `ref <REF>` entries before footprint names - JLC's
                                        models from tools/jlc3d.py)          -> MODELS3D_SET <n> footprint(s)
  models3d.py check [board.kicad_pcb]   every placed footprint: its model resolves, or it has none by design
                                        (mounting holes, test points, jumpers, fiducials, net ties)
                                        -> MODELS3D_OK: ... | MODELS3D_WARN: <n> part(s) without a 3D model: ...
                                        (a warning, exit 0: the order files do not depend on it)
  models3d.py refs [board.kicad_pcb]    "<ref> <lib:footprint>" per placed footprint (export_glb.sh names KiCad's misses)

Run it where KiCad runs (bin/kicad boards/<b> python3 /workspace/wb/models3d.py apply), so the model folder it checks
is the one KiCad uses. Paths default to the board workspace ($PCB_WS; /workspace under bin/kicad):
project/board.kicad_pcb, run/models3d.yaml, specs/models3d.yaml (the workbench's specs/).
Map format (no PyYAML needed, KiCad's python may lack it), one entry per line (tools/set_models.py):
  <footprint name>: <model path> [offset=x,y,z] [rotate=x,y,z] [scale=x,y,z]  # why
  ref <REF>: <model path> [offset=...] [rotate=...]                             # one part (board maps)
  mate <REF>: <model path> [offset=...] [rotate=...]                            # a part shown WITH it, its own
                                                                                  model kept (a cable and the
                                                                                  module on a connector)
offset / rotate / scale are KiCad's model settings (mm, degrees; default none); ${KICAD10_3DMODEL_DIR} (= KiCad's
model folder) and ${KIPRJMOD} (= the project folder) are allowed.
"""
import os, re, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pcbedit import nodes  # noqa: E402
from set_models import add_in, entry_for, load_entries, set_in  # noqa: E402

WS = os.environ.get("PCB_WS", "/workspace")
MODEL_DIRS = [os.environ.get("KICAD10_3DMODEL_DIR"), os.environ.get("KICAD9_3DMODEL_DIR"),
              "/usr/share/kicad/3dmodels",                                   # Debian / the job image
              "/app/extensions/Library/3dmodels",                            # the Flatpak (tools/kpy10)
              "/Applications/KiCad/KiCad.app/Contents/SharedSupport/3dmodels"]  # macOS
# parts that have no body to show: KiCad's libraries give them no model on purpose
NO_BODY = re.compile(r"^(MountingHole|TestPoint|Jumper|NetTie|Fiducial|Symbol)$|MountingHole|TestPoint|Fiducial|"
                     r"NetTie|SolderJumper|^Jumper", re.I)
EXTS = (".step", ".stp", ".STEP", ".STP", ".wrl", ".WRL")  # kicad-cli --subst-models: a STEP of the same name


def model_dir():
    return next((d for d in MODEL_DIRS if d and os.path.isdir(d)), None)


def resolve(path, proj_dir, mdir):
    """The model file `path` names, or None when it does not exist (also with another of KiCad's extensions)."""
    p = path.replace("${KIPRJMOD}", proj_dir)
    if mdir:
        p = re.sub(r"\$\{(KICAD\d*_3DMODEL_DIR|KISYS3DMOD)\}", lambda _: mdir, p)
    p = re.sub(r"\$\{(\w+)\}", lambda m: os.environ.get(m.group(1), m.group(0)), p)
    if "${" in p:
        return None
    cands = [p] if os.path.isabs(p) else [os.path.join(proj_dir, p)] + ([os.path.join(mdir, p)] if mdir else [])
    for c in cands:
        base = os.path.splitext(c)[0]
        for f in [c] + [base + e for e in EXTS]:
            if os.path.isfile(f):
                return f
    return None


def footprints(txt):
    """[(start, end, block, ref, 'lib:name', name, [model paths])] of the placed footprints."""
    out = []
    for s, e, block in nodes(txt, ["footprint"]):
        m = re.match(r'\(footprint "([^"]+)"', block)
        if not m:
            continue
        fpid = m.group(1)
        ref = re.search(r'\(property "Reference" "([^"]*)"', block) or re.search(r'\(fp_text reference "([^"]*)"', block)
        models = re.findall(r'\(model "([^"]+)"', block)
        out.append((s, e, block, ref.group(1) if ref else "?", fpid, fpid.split(":")[-1], models))
    return out


def model_settings(block):
    """[(path, offset, rotate, scale)] of a footprint block's (model ...) nodes (KiCad's defaults where unset)"""
    out = []
    for _s, _e, node in nodes(block[1:], ["model"]):
        m = re.match(r'\(model "([^"]+)"', node)
        if not m:
            continue
        xyz = {}
        for k in ("offset", "rotate", "scale"):
            v = re.search(r"\(" + k + r"\s*\(xyz\s+([-+0-9.eE]+)\s+([-+0-9.eE]+)\s+([-+0-9.eE]+)", node)
            xyz[k] = tuple(float(c) for c in v.groups()) if v else ((1.0,) * 3 if k == "scale" else (0.0,) * 3)
        out.append((m.group(1), xyz["offset"], xyz["rotate"], xyz["scale"]))
    return out


def same_model(block, ent, ignore=()):
    """does the block already carry exactly this entry's model (path and placement)? (`ignore`: the paths of the
    parts shown with it, mate entries)"""
    have = [m for m in model_settings(block) if m[0] not in ignore]
    if len(have) != 1 or have[0][0] != ent["path"]:
        return False
    want = (ent.get("offset") or (0.0,) * 3, ent.get("rotate") or (0.0,) * 3, ent.get("scale") or (1.0,) * 3)
    return all(abs(a - b) < 1e-4 for h, w in zip(have[0][1:], want) for a, b in zip(h, w))


def no_body(fpid):
    lib, _, name = fpid.rpartition(":")
    return bool(NO_BODY.search(lib) or NO_BODY.search(name))


def paths(pcb):
    pcb = pcb or os.path.join(WS, "project", "board.kicad_pcb")
    ws = os.path.dirname(os.path.dirname(os.path.abspath(pcb)))
    return pcb, os.path.dirname(os.path.abspath(pcb)), os.path.join(ws, "specs", "models3d.yaml"), \
        os.path.join(ws, "run", "models3d.yaml")


def plan(pcb=None):
    """[(ref, fpid, entry or None, source)] per placed footprint: the model models3d apply sets (source "board" /
    "standin") or None where it keeps the footprint's own"""
    pcb, proj, wb_map, board_map = paths(pcb)
    standins = load_entries(wb_map) if os.path.exists(wb_map) else {}
    own = load_entries(board_map) if os.path.exists(board_map) else {}
    mdir = model_dir()
    out = []
    for _s, _e, _block, ref, fpid, name, models in footprints(open(pcb).read()):
        ent = entry_for(own, ref, name)
        if ent:
            out.append((ref, fpid, ent, "board"))
        elif name in standins and not any(resolve(m, proj, mdir) for m in models):
            out.append((ref, fpid, standins[name], "standin"))
        else:
            out.append((ref, fpid, None, None))
    return out


def apply(pcb=None):
    pcb, proj, wb_map, board_map = paths(pcb)
    targets = {ref: ent for ref, _f, ent, _src in plan(pcb) if ent}
    own = os.path.exists(board_map) and load_entries(board_map)
    # the parts shown with one (mate <REF>), beside its own model
    mates = {k.split()[1]: v for k, v in (own or {}).items() if k.startswith("mate ") and len(k.split()) == 2}
    mdir = model_dir()
    txt = open(pcb).read()
    out, last, n, notes = [], 0, 0, []
    place = lambda ent: "".join(f" {k} {','.join(f'{v:g}' for v in ent[k])}"  # noqa: E731
                                for k in ("offset", "rotate", "scale") if ent.get(k))
    for s, e, block, ref, fpid, name, models in footprints(txt):
        ent = targets.get(ref)
        mate = mates.get(ref)
        new = block
        if ent is not None and not same_model(block, ent, {mate["path"]} if mate else ()):
            target = ent["path"]
            if resolve(target, proj, mdir):
                new = set_in(new, target, ent.get("offset"), ent.get("rotate"), ent.get("scale"))
                notes.append(f"  {ref} {fpid} -> {target}{place(ent)}")
            else:
                notes.append(f"  {ref} {fpid}: stand-in {target} does not exist here - not set")
        if mate:
            if resolve(mate["path"], proj, mdir):
                new = add_in(new, mate["path"], mate.get("offset"), mate.get("rotate"), mate.get("scale"))
                if new != block:
                    notes.append(f"  {ref} {fpid} + {mate['path']}{place(mate)}")
            else:
                notes.append(f"  {ref} {fpid}: {mate['path']} does not exist here - not added")
        if new == block:
            continue
        out.append(txt[last:s])
        out.append(new)
        last = e
        n += 1
    out.append(txt[last:])
    if n:
        open(pcb, "w").write("".join(out))
    if notes:
        print("\n".join(notes))
    print(f"MODELS3D_SET {n} footprint(s) (stand-ins: {os.path.relpath(wb_map, os.path.dirname(proj))}"
          f"{', board map run/models3d.yaml' if own else ''}; model folder {mdir or 'NOT FOUND'})")
    return 0


def check(pcb=None):
    pcb, proj, _, _ = paths(pcb)
    mdir = model_dir()
    fps = footprints(open(pcb).read())
    missing, by_design = [], []
    for _s, _e, _b, ref, fpid, _name, models in fps:
        if any(resolve(m, proj, mdir) for m in models):
            continue
        if no_body(fpid):
            by_design.append(ref)
            continue
        why = "model file missing: " + models[0] if models else "no model in the footprint"
        missing.append((ref, fpid, why))
    for ref, fpid, why in missing:
        print(f"WARN  no 3D model: {ref} {fpid} ({why})")
    if mdir is None:
        print("MODELS3D_WARN: KiCad's 3D model folder not found here - run this through bin/kicad")
        return 0
    have = len(fps) - len(missing) - len(by_design)
    design = f" ({len(by_design)} without one by design: {', '.join(by_design[:8])}{' ...' if len(by_design) > 8 else ''})" \
        if by_design else ""
    if not missing:
        print(f"MODELS3D_OK: all {have} parts with a body have a 3D model{design}")
        return 0
    shown = "; ".join(f"{r} {f}" for r, f, _ in missing[:6]) + (f"; +{len(missing) - 6} more" if len(missing) > 6 else "")
    print(f"MODELS3D_WARN: {len(missing)} of {len(missing) + have} part(s) without a 3D model: {shown} - JLC's own "
          "model (tools/jlc3d.py boards/<b>) or a checked stand-in in run/models3d.yaml (docs/AGENT_GUIDE.md section 6)")
    return 0


def refs(pcb=None):
    pcb, _, _, _ = paths(pcb)
    for _s, _e, _b, ref, fpid, _name, _m in footprints(open(pcb).read()):
        print(ref, fpid)
    return 0


def main():
    if len(sys.argv) < 2 or sys.argv[1] not in ("apply", "check", "refs"):
        print(__doc__)
        return 2
    return {"apply": apply, "check": check, "refs": refs}[sys.argv[1]](sys.argv[2] if len(sys.argv) > 2 else None)


if __name__ == "__main__":
    sys.exit(main())
