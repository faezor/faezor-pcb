#!/usr/bin/env python3
"""Generate KiCad footprints that have no stock / JLC equivalent (large BGAs).

  bga(name, balls, pad_d, body, mask_d=None, descr="")  -> .kicad_mod text
    balls: [(ball_name, x_mm, y_mm)] in the vendor's convention (Y UP, top view,
    origin = package centre) - flipped to KiCad's Y down here.
Pads are NSMD circles (copper pad_d, mask opening mask_d). Courtyard = body + 0.5 mm,
fab outline = body with a pin-1 chamfer, silk = corner marks + pin-1 dot.
"""
import uuid


def _f(v):
    return f"{v:.4f}".rstrip("0").rstrip(".")


def bga(name, balls, pad_d, body, mask_d=None, descr="", lib_tags="BGA"):
    bw, bh = body
    hx, hy = bw / 2, bh / 2
    mask = mask_d if mask_d else pad_d + 0.1
    s = [f'(footprint "{name}"\n\t(version 20241229)\n\t(generator "pcb-workbench-fpgen")\n\t(generator_version "9.0")\n'
         f'\t(layer "F.Cu")\n\t(descr "{descr}")\n\t(tags "{lib_tags}")\n\t(attr smd)\n']
    for k, v, y, lay in (("Reference", "REF**", -hy - 1.2, "F.SilkS"), ("Value", name, hy + 1.2, "F.Fab")):
        s.append(f'\t(property "{k}" "{v}" (at 0 {_f(y)} 0) (layer "{lay}") (uuid "{uuid.uuid4()}")\n'
                 f'\t\t(effects (font (size 1 1) (thickness 0.15))))\n')
    c = min(1.0, bw / 10)
    fab = [(-hx + c, -hy), (hx, -hy), (hx, hy), (-hx, hy), (-hx, -hy + c)]
    pts = " ".join(f"(xy {_f(x)} {_f(y)})" for x, y in fab)
    s.append(f'\t(fp_poly (pts {pts}) (stroke (width 0.1) (type solid)) (fill no) (layer "F.Fab") (uuid "{uuid.uuid4()}"))\n')
    cy = 0.5
    s.append(f'\t(fp_rect (start {_f(-hx - cy)} {_f(-hy - cy)}) (end {_f(hx + cy)} {_f(hy + cy)}) '
             f'(stroke (width 0.05) (type solid)) (fill no) (layer "F.CrtYd") (uuid "{uuid.uuid4()}"))\n')
    m, L = 0.11, min(1.5, bw / 6)
    for sx in (-1, 1):
        for sy in (-1, 1):
            x, y = sx * (hx + m), sy * (hy + m)
            s.append(f'\t(fp_line (start {_f(x)} {_f(y)}) (end {_f(x - sx * L)} {_f(y)}) (stroke (width 0.12) (type solid)) (layer "F.SilkS") (uuid "{uuid.uuid4()}"))\n')
            s.append(f'\t(fp_line (start {_f(x)} {_f(y)}) (end {_f(x)} {_f(y - sy * L)}) (stroke (width 0.12) (type solid)) (layer "F.SilkS") (uuid "{uuid.uuid4()}"))\n')
    s.append(f'\t(fp_circle (center {_f(-hx - 0.6)} {_f(-hy - 0.6)}) (end {_f(-hx - 0.45)} {_f(-hy - 0.6)}) '
             f'(stroke (width 0.3) (type solid)) (fill yes) (layer "F.SilkS") (uuid "{uuid.uuid4()}"))\n')
    for bname, x, y in balls:
        s.append(f'\t(pad "{bname}" smd circle (at {_f(x)} {_f(-y)}) (size {_f(pad_d)} {_f(pad_d)}) '
                 f'(layers "F.Cu" "F.Mask" "F.Paste") (solder_mask_margin {_f((mask - pad_d) / 2)}) (uuid "{uuid.uuid4()}"))\n')
    s.append(")\n")
    return "".join(s)


def grid_balls(rows, cols, pitch, depop=(), row_names="ABCDEFGHJKLMNPRTUVWY"):
    """Regular matrix, JEDEC row letters (no I O Q S X Z), A1 top-left in top view."""
    names = list(row_names) + [a + b for a in "A" for b in row_names]
    out = []
    for r in range(rows):
        for c in range(cols):
            n = f"{names[r]}{c + 1}"
            if n in depop:
                continue
            out.append((n, (c - (cols - 1) / 2) * pitch, ((rows - 1) / 2 - r) * pitch))
    return out


def dual_row(name, n, pitch, row_pitch, pad_w, pad_l, body, descr="", pin1_at="right", odd_row="top", holddown=None):
    """Two-row SMD board-to-board connector, top view: pins run along x, odd/even rows at
    y = -/+ row_pitch/2 (odd_row="top") and pin 1 at the +x (pin1_at="right") or -x end.
    Pad n and n+1 share an x position (odd/even pair).
    holddown=(offset, width): 4 unnumbered ("MP") lands at +-(last contact + offset) on both rows
    (e.g. Hirose DF40 note 2: corner contacts act as metal hold-downs, 0.35 wide at +0.475)."""
    half = (n // 2 - 1) * pitch / 2
    bw, bh = body
    s = [f'(footprint "{name}"\n\t(version 20241229)\n\t(generator "pcb-workbench-fpgen")\n\t(generator_version "9.0")\n'
         f'\t(layer "F.Cu")\n\t(descr "{descr}")\n\t(tags "connector board-to-board")\n\t(attr smd)\n']
    for k, v, y, lay in (("Reference", "REF**", -bh / 2 - 1.2, "F.SilkS"), ("Value", name, bh / 2 + 1.2, "F.Fab")):
        s.append(f'\t(property "{k}" "{v}" (at 0 {_f(y)} 0) (layer "{lay}") (uuid "{uuid.uuid4()}")\n'
                 f'\t\t(effects (font (size 1 1) (thickness 0.15))))\n')
    s.append(f'\t(fp_rect (start {_f(-bw / 2)} {_f(-bh / 2)}) (end {_f(bw / 2)} {_f(bh / 2)}) '
             f'(stroke (width 0.1) (type solid)) (fill no) (layer "F.Fab") (uuid "{uuid.uuid4()}"))\n')
    cx, cy = bw / 2 + 0.25, max(bh / 2, row_pitch / 2 + pad_l / 2) + 0.25
    s.append(f'\t(fp_rect (start {_f(-cx)} {_f(-cy)}) (end {_f(cx)} {_f(cy)}) '
             f'(stroke (width 0.05) (type solid)) (fill no) (layer "F.CrtYd") (uuid "{uuid.uuid4()}"))\n')
    sgn = 1 if pin1_at == "right" else -1
    ysgn = -1 if odd_row == "top" else 1
    s.append(f'\t(fp_circle (center {_f(sgn * (half + 0.6))} {_f(ysgn * (row_pitch / 2 + pad_l / 2 + 0.35))}) '
             f'(end {_f(sgn * (half + 0.6) + 0.12)} {_f(ysgn * (row_pitch / 2 + pad_l / 2 + 0.35))}) '
             f'(stroke (width 0.25) (type solid)) (fill yes) (layer "F.SilkS") (uuid "{uuid.uuid4()}"))\n')
    for i in range(n):
        num = i + 1
        k = i // 2
        x = sgn * (half - k * pitch)
        y = ysgn * row_pitch / 2 * (1 if num % 2 else -1)
        s.append(f'\t(pad "{num}" smd rect (at {_f(x)} {_f(y)}) (size {_f(pad_w)} {_f(pad_l)}) '
                 f'(layers "F.Cu" "F.Mask" "F.Paste") (uuid "{uuid.uuid4()}"))\n')
    if holddown:
        off, hw = holddown
        for sx in (-1, 1):
            for sy in (-1, 1):
                s.append(f'\t(pad "MP" smd rect (at {_f(sx * (half + off))} {_f(sy * row_pitch / 2)}) (size {_f(hw)} {_f(pad_l)}) '
                         f'(layers "F.Cu" "F.Mask" "F.Paste") (uuid "{uuid.uuid4()}"))\n')
    s.append(")\n")
    return "".join(s)
