#!/usr/bin/env python3
"""Pull single parts out of a board's STEP assembly (e.g. a vendor's evaluation board) as their own STEP models.

  cache/occ-venv/bin/python tools/step_parts.py index <assembly.stp> <index.json>
      every component instance: name, product, world bounding box, world placement (4x4)
  cache/occ-venv/bin/python tools/step_parts.py extract <assembly.stp> <instance name> <out.step> \\
      --to-local <tx> <ty> <rot_deg> [--flip-y]
      the instance as placed, moved into a footprint's frame: translated by (-tx, -ty) (the footprint origin in the
      assembly's frame), rotated by -rot_deg about z, bottom at z = 0; colours kept

Needs the OpenCASCADE bindings (pip install cadquery-ocp, e.g. into cache/occ-venv).
"""
import json, math, sys

from OCP.BRepBndLib import BRepBndLib
from OCP.Bnd import Bnd_Box
from OCP.IFSelect import IFSelect_RetDone
from OCP.STEPCAFControl import STEPCAFControl_Reader, STEPCAFControl_Writer
from OCP.TCollection import TCollection_ExtendedString
from OCP.TDataStd import TDataStd_Name
from OCP.TDF import TDF_Label
try:
    from OCP.TDF import TDF_LabelSequence
except ImportError:  # OCP 8: NCollection sequences live in OCP.OCP.collections
    from OCP.OCP.collections import Sequence_TDF_Label as TDF_LabelSequence
from OCP.TDocStd import TDocStd_Document
from OCP.XCAFDoc import XCAFDoc_DocumentTool
from OCP.TopLoc import TopLoc_Location


def load(path):
    doc = TDocStd_Document(TCollection_ExtendedString("doc"))
    r = STEPCAFControl_Reader()
    r.SetNameMode(True)
    r.SetColorMode(True)
    r.SetLayerMode(True)
    if r.ReadFile(path) != IFSelect_RetDone:
        raise SystemExit(f"cannot read {path}")
    r.Transfer(doc)
    return doc


def seq(s):
    """the labels of a label sequence (OCP 7: Length/Value, OCP 8: iterable)"""
    if hasattr(s, "Length"):
        return [s.Value(i) for i in range(1, s.Length() + 1)]
    return list(s)


def name_of(label):
    a = TDataStd_Name()
    if label.FindAttribute(TDataStd_Name.GetID_s(), a):
        return a.Get().ToExtString()
    return ""


def walk(st, label, loc, out, depth=0, path=""):
    """component instances below an assembly label, with their accumulated world location"""
    comps = TDF_LabelSequence()
    st.GetComponents_s(label, comps, False)
    for c in seq(comps):
        cloc = loc.Multiplied(st.GetLocation_s(c))
        ref = TDF_Label()
        st.GetReferredShape_s(c, ref)
        inst, prod = name_of(c), name_of(ref)
        out.append((depth, path + "/" + inst, prod, c, ref, cloc))
        if st.IsAssembly_s(ref) and depth < 3:
            walk(st, ref, cloc, out, depth + 1, path + "/" + inst)


def bbox(shape):
    b = Bnd_Box()
    BRepBndLib.Add_s(shape, b)
    a, c = b.CornerMin(), b.CornerMax()  # (Get() returns an unbound struct in OCP 8)
    return [a.X(), a.Y(), a.Z(), c.X(), c.Y(), c.Z()]


def index(path, out_json):
    doc = load(path)
    st = XCAFDoc_DocumentTool.ShapeTool_s(doc.Main())
    roots = TDF_LabelSequence()
    st.GetFreeShapes(roots)
    items = []
    for r in seq(roots):
        walk(st, r, TopLoc_Location(), items)
    rows = []
    for depth, p, prod, c, ref, cloc in items:
        shp = st.GetShape_s(ref).Moved(cloc)
        t = cloc.Transformation()
        m = [[t.Value(r, k) for k in range(1, 5)] for r in range(1, 4)]
        try:
            bb = bbox(shp)
        except Exception:
            bb = None
        rows.append({"depth": depth, "path": p, "product": prod, "bbox": bb, "trsf": m})
    json.dump(rows, open(out_json, "w"), indent=0)
    print(f"INDEX_OK {len(rows)} instances -> {out_json}")


def fp_pads(path):
    """pin -> (x, y) of a .kicad_mod's pads in the 3D frame (y up)"""
    import re
    out = {}
    for m in re.finditer(r'\(pad "([^"]+)" \w+ \w+\s*\(at ([-\d.]+) ([-\d.]+)', open(path).read()):
        out.setdefault(m.group(1), (float(m.group(2)), -float(m.group(3))))
    return out


def fit(src, dst, origin):
    """the rotation (0/90/180/270) and translation that put the assembly's pads (pin -> xy, about `origin`) onto the
    footprint's: (rot, t, rms error mm, pins matched)"""
    common = [k for k in src if k in dst]
    best, errs = None, []
    for rot in (0, 90, 180, 270):
        c, s_ = math.cos(math.radians(rot)), math.sin(math.radians(rot))
        v = {k: (c * (src[k][0] - origin[0]) - s_ * (src[k][1] - origin[1]),
                 s_ * (src[k][0] - origin[0]) + c * (src[k][1] - origin[1])) for k in common}
        tx = sum(dst[k][0] - v[k][0] for k in common) / len(common)
        ty = sum(dst[k][1] - v[k][1] for k in common) / len(common)
        err = math.sqrt(sum((dst[k][0] - v[k][0] - tx) ** 2 + (dst[k][1] - v[k][1] - ty) ** 2 for k in common) / len(common))
        errs.append(err)
        if best is None or err < best[2]:
            best = (rot, (tx, ty), err, len(common))
    second = sorted(errs)[1]
    return best + (second,)


def extract(asm, jobs_json):
    """jobs: [{instance: "/COMPONENTS/U1", pads: {pin: [x, y]} (assembly frame), footprint: <.kicad_mod>,
    out: <.step>}] - each instance moved onto its footprint (pads fitted pin by pin), written with its colours"""
    from OCP.gp import gp_Trsf, gp_Vec, gp_Ax1, gp_Pnt, gp_Dir
    from OCP.STEPControl import STEPControl_AsIs
    from OCP.Interface import Interface_Static
    jobs = json.load(open(jobs_json))
    doc = load(asm)
    st = XCAFDoc_DocumentTool.ShapeTool_s(doc.Main())
    items = []
    roots = TDF_LabelSequence()
    st.GetFreeShapes(roots)
    for r in seq(roots):
        walk(st, r, TopLoc_Location(), items)
    by = {p: (c, ref, loc) for _, p, _, c, ref, loc in items}
    for j in jobs:
        c, ref, loc = by[j["instance"]]
        t = loc.Transformation()
        origin = (t.Value(1, 4), t.Value(2, 4))
        src = {k: tuple(v) for k, v in j["pads"].items()}
        rot, (tx, ty), err, n, second = fit(src, fp_pads(j["footprint"]), origin)
        # assembly pad data can be test-access points near a pad's end, not its centre (QFNs: ~0.1 mm): the
        # rotation must be clearly the best, the rest within 0.3 mm
        if err > 0.3 or second < 3 * err:
            print(f"FIT_BAD {j['instance']} -> {j['footprint']}: best rot {rot}, rms {err:.3f} mm (next {second:.3f}) over {n} pins")
            continue
        # world -> footprint: translate the instance origin to 0, rotate, translate by t
        m1 = gp_Trsf(); m1.SetTranslation(gp_Vec(-origin[0], -origin[1], 0))
        m2 = gp_Trsf(); m2.SetRotation(gp_Ax1(gp_Pnt(0, 0, 0), gp_Dir(0, 0, 1)), math.radians(rot))
        m3 = gp_Trsf(); m3.SetTranslation(gp_Vec(tx, ty, 0))
        tot = m3.Multiplied(m2).Multiplied(m1).Multiplied(t)
        asm_l = st.NewShape()
        st.AddComponent(asm_l, ref, TopLoc_Location(tot))
        TDataStd_Name.Set_s(asm_l, TCollection_ExtendedString(j.get("name", "part")))
        st.UpdateAssemblies()
        w = STEPCAFControl_Writer()
        w.SetColorMode(True)
        w.SetNameMode(True)
        Interface_Static.SetCVal_s("write.step.schema", "AP214IS")
        w.Transfer(asm_l, STEPControl_AsIs)
        w.Write(j["out"])
        print(f"EXTRACT_OK {j['instance']} -> {j['out']}: rot {rot}, offset ({tx:.3f}, {ty:.3f}), rms {err:.4f} mm over {n} pins")


def filter_solids(path, out, zmin_keep, body_colour=None):
    """the model's solids that do not reach below z = zmin_keep, each with its colour (a vendor model's 'balls'
    that stick through the package top: an LPDDR4X there)"""
    from OCP.TopExp import TopExp_Explorer
    from OCP.TopAbs import TopAbs_SOLID, TopAbs_FACE
    from OCP.Quantity import Quantity_Color, Quantity_TypeOfColor
    from OCP.XCAFDoc import XCAFDoc_ColorSurf, XCAFDoc_ColorGen
    from OCP.STEPControl import STEPControl_AsIs
    doc = load(path)
    st = XCAFDoc_DocumentTool.ShapeTool_s(doc.Main())
    ct = XCAFDoc_DocumentTool.ColorTool_s(doc.Main())
    roots = TDF_LabelSequence()
    st.GetFreeShapes(roots)
    new = TDocStd_Document(TCollection_ExtendedString("out"))
    nst = XCAFDoc_DocumentTool.ShapeTool_s(new.Main())
    nct = XCAFDoc_DocumentTool.ColorTool_s(new.Main())
    kept = dropped = 0
    for r in seq(roots):
        e = TopExp_Explorer(st.GetShape_s(r), TopAbs_SOLID)
        while e.More():
            so = e.Current()
            e.Next()
            if bbox(so)[2] < zmin_keep:
                dropped += 1
                continue
            col = Quantity_Color()
            found = any(ct.GetColor(so, t, col) for t in (XCAFDoc_ColorSurf, XCAFDoc_ColorGen))
            if not found:
                f = TopExp_Explorer(so, TopAbs_FACE)
                found = f.More() and any(ct.GetColor(f.Current(), t, col) for t in (XCAFDoc_ColorSurf, XCAFDoc_ColorGen))
            # the placement baked into the geometry: a located solid becomes an instance in the new document and its
            # colour a context-dependent style, which KiCad's STEP reader ignores
            from OCP.BRepBuilderAPI import BRepBuilderAPI_Transform
            plain = BRepBuilderAPI_Transform(so.Located(TopLoc_Location()), so.Location().Transformation(), True).Shape()
            lab = nst.AddShape(plain, False)
            if body_colour and (bbox(so)[3] - bbox(so)[0]) * (bbox(so)[4] - bbox(so)[1]) >= 4.0:
                found = False  # a package body recoloured (an eMMC shown light grey; the part is black)
            if not found:  # no colour in the vendor model: a package body near-black, a small mark light grey
                b_ = bbox(so)
                small = (b_[3] - b_[0]) * (b_[4] - b_[1]) < 1.0
                col = (Quantity_Color(0.8, 0.8, 0.8, Quantity_TypeOfColor.Quantity_TOC_sRGB) if small
                       else Quantity_Color(0.16, 0.16, 0.17, Quantity_TypeOfColor.Quantity_TOC_sRGB))  # as KiCad's black ICs
            nct.SetColor(lab, col, XCAFDoc_ColorSurf)
            kept += 1
    w = STEPCAFControl_Writer()
    w.SetColorMode(True)
    w.Transfer(new, STEPControl_AsIs)  # the whole document: colours of free shapes are written, of a label's parts not
    w.Write(out)
    print(f"FILTER_OK {path} -> {out}: {kept} solids kept, {dropped} below z {zmin_keep} dropped")


def transform(path, out, rows):
    """the whole model moved by a rigid 3x4 matrix (rows: x' y' z' in terms of x y z 1), colours kept - a vendor
    model drawn in another frame (Hirose: length along z, height along y) into KiCad's (x, y on the board, z up)"""
    from OCP.gp import gp_Trsf
    from OCP.STEPControl import STEPControl_AsIs
    doc = load(path)
    st = XCAFDoc_DocumentTool.ShapeTool_s(doc.Main())
    t = gp_Trsf()
    t.SetValues(*rows[0], *rows[1], *rows[2])
    roots = TDF_LabelSequence()
    st.GetFreeShapes(roots)
    asm = st.NewShape()
    for r in seq(roots):
        st.AddComponent(asm, r, TopLoc_Location(t))
    st.UpdateAssemblies()
    w = STEPCAFControl_Writer()
    w.SetColorMode(True)
    w.Transfer(asm, STEPControl_AsIs)
    w.Write(out)
    print(f"TRANSFORM_OK {path} -> {out}")


if __name__ == "__main__":
    if sys.argv[1] == "transform":
        transform(sys.argv[2], sys.argv[3], json.loads(sys.argv[4]))
    elif sys.argv[1] == "filter":
        filter_solids(sys.argv[2], sys.argv[3], float(sys.argv[4]))
    elif sys.argv[1] == "index":
        index(sys.argv[2], sys.argv[3])
    elif sys.argv[1] == "extract":
        extract(sys.argv[2], sys.argv[3])
