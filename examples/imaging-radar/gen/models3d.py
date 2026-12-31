#!/usr/bin/env python3
"""The 3D bodies that KiCad's library does not have, drawn from the data sheets' dimensions -> project/3d/*.step
(run/models3d.yaml sets them on the footprints). Plain shapes for the 3D view: right in size and position, no markings.

  <python with build123d> gen/models3d.py        (cad/requirements.lock has build123d)

Frame: KiCad's model frame, mm: x right, y up (a footprint's y points down), z = 0 the board's surface.
"""
import os

from build123d import Box, Color, Compound, Cylinder, Pos, Rot, export_step, fillet, Axis

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "project", "3d")
BLACK, GREY, METAL, GOLD = Color(0.08, 0.08, 0.09), Color(0.55, 0.57, 0.6), Color(0.75, 0.75, 0.76), Color(0.83, 0.69, 0.36)
WHITE, ORANGE = Color(0.88, 0.88, 0.85), Color(0.9, 0.42, 0.1)


def part(shape, color):
    shape.color = color
    return shape


def box(x0, x1, y0, y1, z0, z1, color):
    return part(Pos((x0 + x1) / 2, (y0 + y1) / 2, (z0 + z1) / 2) * Box(x1 - x0, y1 - y0, z1 - z0), color)


def save(name, parts):
    os.makedirs(OUT, exist_ok=True)
    export_step(Compound(label=name, children=parts), os.path.join(OUT, name + ".step"))
    print("MODEL_OK", name, len(parts), "solids")


def bga(name, w, h, height, balls, r, stand, color=BLACK):
    """a ball grid package: the body on its balls, a dot at ball A1 (top left)"""
    s = r * 1.5
    ps = [box(x - s / 2, x + s / 2, y - s / 2, y + s / 2, 0, stand, METAL) for x, y in balls]
    ps.append(box(-w / 2, w / 2, -h / 2, h / 2, stand, height, color))
    ps.append(part(Pos(-w / 2 + 1, h / 2 - 1, height) * Cylinder(0.3, 0.02), WHITE))
    save(name, ps)


def iwr6843aop():
    # TI ALP0180A: 15 x 15 mm, 0.8 mm pitch, 18 x 18 grid with a ring of three rows; 0.965 mm high at most. The
    # antennas are in the package's top
    at = [-6.8 + 0.8 * i for i in range(18)]
    balls = [(at[i], at[j]) for i in range(18) for j in range(18) if min(i, j) < 3 or max(i, j) > 14]
    assert len(balls) == 180
    bga("IWR6843AOP", 15, 15, 0.95, balls, 0.2, 0.25, Color(0.07, 0.16, 0.13))


def ddr3():
    # Micron JT: 8 x 14 mm, 96 balls, 0.8 mm pitch, 9 x 16 grid without columns 4 - 6; 1.2 mm high at most
    balls = [(x * k, -6 + 0.8 * j) for x in (1.6, 2.4, 3.2) for k in (-1, 1) for j in range(16)]
    bga("FBGA-96_8x14mm", 8, 14, 1.1, balls, 0.23, 0.3)


def wqfn30():
    # TI RNH0030A: 2.5 x 4.5 mm, 0.4 mm pitch, 0.8 mm high at most
    ps = [box(-1.25, 1.25, -2.25, 2.25, 0.02, 0.75, BLACK), box(-0.6, 0.6, -1.6, 1.6, 0, 0.02, METAL)]
    for i in range(10):
        y = -1.8 + 0.4 * i
        ps += [box(s * 1.05 - 0.21, s * 1.05 + 0.21, y - 0.1, y + 0.1, 0, 0.2, METAL) for s in (-1, 1)]
    for i in range(5):
        x = -0.8 + 0.4 * i
        ps += [box(x - 0.1, x + 0.1, s * 2.05 - 0.21, s * 2.05 + 0.21, 0, 0.2, METAL) for s in (-1, 1)]
    ps.append(part(Pos(-0.9, 1.9, 0.75) * Cylinder(0.12, 0.02), WHITE))
    save("WQFN-30_2.5x4.5mm", ps)


def vqfn_hr9():
    # TI RWY0009A: 2 x 3 mm, 1.0 mm high at most, bars under the body
    ps = [box(-1, 1, -1.5, 1.5, 0.02, 0.95, BLACK)]
    for y in (-0.5, 0, 0.5):
        ps.append(box(-1.01, 1.01, y - 0.125, y + 0.125, 0, 0.2, METAL))
    for sy in (-1, 1):
        ps.append(box(-0.125, 0.125, sy * 1.3 - 0.21, sy * 1.3 + 0.21, 0, 0.2, METAL))
        ps += [box(sx * 0.76 - 0.25, sx * 0.76 + 0.25, sy * 1.26 - 0.25, sy * 1.26 + 0.25, 0, 0.2, METAL) for sx in (-1, 1)]
    ps.append(part(Pos(-0.75, 1.25, 0.95) * Cylinder(0.12, 0.02), WHITE))
    save("VQFN-HR-9_2x3mm", ps)


def wago():
    # WAGO 2604-1106: 32.4 wide, 16.7 high, 16.3 deep plus 2.9 of lever tips, pins 0.8 x 1.0, 5.0 mm pitch, two rows
    # 8.2 apart; the wires enter at the front (-y)
    ps = [box(-16.1, 16.3, -9.3, 7.0, 0, 13.6, GREY)]
    for i in range(6):
        x = -12.5 + 5 * i
        ps.append(box(x - 2.1, x + 2.1, -12.2, 5.5, 13.6, 15.6, ORANGE))
        ps.append(box(x - 2.1, x + 2.1, 3.0, 5.5, 15.6, 16.7, ORANGE))
        ps.append(box(x - 1.7, x + 1.7, -9.34, -9.3, 3.4, 7.4, BLACK))
        for y in (-4.1, 4.1):
            ps.append(box(x - 0.4, x + 0.4, y - 0.5, y + 0.5, -4.0, 0, METAL))
    save("WAGO_2604-1106", ps)


def usb_c():
    # Molex 105450-0101: 24 contacts, shell 8.94 x 3.26 mm, legs in four slots, the opening at the front (-y)
    y0, y1 = -4.5, 2.7
    outer = Pos(0, (y0 + y1) / 2, 1.63) * Box(8.94, y1 - y0, 3.26)
    outer = fillet(outer.edges().filter_by(Axis.Y), 1.2)
    inner = Pos(0, (y0 + y1) / 2 - 0.6, 1.63) * Box(8.34, y1 - y0, 2.66)
    inner = fillet(inner.edges().filter_by(Axis.Y), 1.0)
    ps = [part(outer - inner, METAL), box(-3.34, 3.34, -3.9, 2.1, 1.28, 1.98, BLACK),
          box(-4.0, 4.0, 1.7, 3.0, 0.1, 2.9, BLACK)]
    for sx in (-1, 1):
        ps.append(box(sx * 4.32 - 0.15, sx * 4.32 + 0.15, 2.2, 3.4, -0.8, 1.2, METAL))
        ps.append(box(sx * 4.32 - 0.15, sx * 4.32 + 0.15, -3.4, -1.7, -0.8, 1.2, METAL))
    row_a = [-3, -2.5, -2, -1.5, -1, -0.5, 0.5, 1, 1.5, 2, 2.5, 3]
    ps += [box(x - 0.1, x + 0.1, 2.95, 3.5, 0, 0.15, GOLD) for x in row_a]
    save("USB_C_Molex_105450-0101", ps)


def fpc24():
    # Jushuo AFC01-S24FCA-00: 24 contacts, 0.5 mm pitch, flip cover, 2.0 mm high, the flex enters at the front (-y)
    ps = [box(-8.2, 8.2, -4.0, -0.3, 0.05, 1.9, WHITE), box(-7.0, 7.0, -5.45, -4.0, 0.3, 1.7, BLACK)]
    ps += [box(-5.85 + 0.5 * i, -5.65 + 0.5 * i, -0.3, 0.5, 0, 0.2, GOLD) for i in range(24)]
    ps += [box(s * 7.45 - 0.7, s * 7.45 + 0.7, -3.3, -2.1, 0, 0.25, METAL) for s in (-1, 1)]
    save("FPC_24P_0.5mm", ps)


def vqfn_hr14():
    # TI RJR0014A: 4 x 3.5 mm, 1.0 mm high at most
    ps = [box(-2, 2, -1.75, 1.75, 0.02, 0.95, BLACK), box(-0.2, 2.01, -0.2, 0.2, 0, 0.2, METAL)]
    for sx, x in ((-1, -1.68), (1, 1.6)):
        ps += [box(x - 0.17, x + 0.17, sy * 1.35 - 0.41, sy * 1.35 + 0.41, 0, 0.2, METAL) for sy in (-1, 1)]
    ps += [box(-2.01, -1.5, y - 0.12, y + 0.12, 0, 0.2, METAL) for y in (-0.525, 0, 0.525)]
    for sy in (-1, 1):
        ps += [box(x - 0.12, x + 0.12, sy * 1.55 - 0.21, sy * 1.55 + 0.21, 0, 0.2, METAL) for x in (-1.125, -0.625, 0.45)]
    ps.append(part(Pos(-1.6, 1.35, 0.95) * Cylinder(0.15, 0.02), WHITE))
    save("VQFN-HR-14_4x3.5mm", ps)


def choke():
    # Murata DLW43MH: 4.5 x 3.2 mm, 2.7 mm high, four terminals
    ps = [box(-2.25, 2.25, -1.6, 1.6, 0.05, 2.7, BLACK)]
    ps += [box(sx * 2.05 - 0.25, sx * 2.05 + 0.25, sy * 0.7 - 0.3, sy * 0.7 + 0.3, 0, 0.9, METAL)
           for sx in (-1, 1) for sy in (-1, 1)]
    save("DLW43MH", ps)


for f in (iwr6843aop, ddr3, wqfn30, vqfn_hr9, vqfn_hr14, wago, usb_c, fpc24, choke):
    f()
