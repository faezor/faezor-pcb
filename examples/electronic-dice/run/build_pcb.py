#!/usr/bin/env python3
"""Placement + planes of the USB-C electronic dice (KiCad python; run from the board's workspace):
  cd $PCB_WS && $KPY run/build_pcb.py      -> project/board.kicad_pcb (+ .kicad_pro), zones unfilled
Pad nets come from run/state/circuit_graph.json. Then: refill_zones.py, copy to run/state/board_prerouting.*.

Floorplan (mm, origin top-left, y down; board 52 x 36, parts on top only):
  USB-C at the left edge, LDO + CC resistors top-left, STM32G030 in the middle, 3x3 LED dice face on the right with
  one resistor under each LED, button and SWD header along the bottom.
"""
import os, sys

WS = os.environ.get("PCB_WS", "/workspace")
sys.path.insert(0, os.path.join(WS, "wb"))
import pcbnew  # noqa: E402
import graphlib  # noqa: E402

# KiCad 10's own footprint library (not KICAD_FP_DIR: tools/ws.sh points that at cache/kicad9_fp, the KiCad 9 copy older
# boards pin - its HRO USB-C names the shield pads S1, KiCad 10's SH)
FPLIB = next((d for d in (os.environ.get("KICAD10_FOOTPRINT_DIR"), "/usr/share/kicad/footprints",
                          "/app/extensions/Library/footprints",
                          "/Applications/KiCad/KiCad.app/Contents/SharedSupport/footprints")
              if d and os.path.isdir(os.path.join(d, "Connector_USB.pretty"))), None)
assert FPLIB, "KiCad 10's footprint library not found (set KICAD10_FOOTPRINT_DIR)"
W, H = 52.0, 36.0
MM = pcbnew.FromMM

# ref: (x, y, rotation deg) - footprint origin
PLACE = {
    "J1": (3.65, 18.0, 270),    # HRO TYPE-C-31-M-12: opening flush with x = 0
    "R1": (10.4, 14.6, 0), "R2": (10.4, 21.4, 0),     # CC pull-downs
    "U2": (14.0, 6.0, 0), "C1": (10.4, 11.8, 0), "C2": (10.2, 6.0, 90), "C3": (17.5, 6.0, 90),
    "U1": (22.0, 18.0, 180),    # pins 1..10 on the right (PA0..PA3 at the top right, towards the LEDs)
    "C4": (27.6, 17.9, 0),      # NRST (pin 6)
    "C5": (27.6, 19.6, 0), "C6": (27.6, 21.4, 0),       # VDD (pin 4): 100 nF next to it, 4.7 uF below
    "SW1": (27.5, 31.0, 0),
    "J2": (13.0, 33.0, 90),     # SWD header, horizontal
}
LED_X = (33.0, 40.0, 47.0)
LED_Y = (11.0, 18.0, 25.0)
FACE_POS = [(0, 0), (0, 2), (1, 0), (1, 1), (1, 2), (2, 0), (2, 2)]
for i, (r, c) in enumerate(FACE_POS):
    PLACE[f"D{i + 1}"] = (LED_X[c], LED_Y[r], 0)
    PLACE[f"R{i + 3}"] = (LED_X[c], LED_Y[r] + 2.4, 0)
GND_VIAS = [(29.7, 17.9), (29.7, 19.6), (29.7, 21.4), (12.5, 8.0), (19.2, 5.2), (12.4, 21.4), (31.0, 9.0), (49.5, 28.0)]
HEADER = ["GND", "SWCLK", "SWDIO", "NRST"]


def load_fp(fpid):
    lib, name = fpid.split(":")
    fp = pcbnew.FootprintLoad(os.path.join(FPLIB, lib + ".pretty"), name)
    assert fp, fpid
    fp.SetFPID(pcbnew.LIB_ID(lib, name))
    return fp


def text(board, s, x, y, size=0.8, layer=pcbnew.F_SilkS, just=0, rot=0):
    t = pcbnew.PCB_TEXT(board)
    t.SetText(s)
    t.SetPosition(pcbnew.VECTOR2I(MM(x), MM(y)))
    t.SetLayer(layer)
    t.SetTextSize(pcbnew.VECTOR2I(MM(size), MM(size)))
    t.SetTextThickness(MM(0.15 if size >= 0.8 else 0.12))
    t.SetHorizJustify({-1: pcbnew.GR_TEXT_H_ALIGN_LEFT, 0: pcbnew.GR_TEXT_H_ALIGN_CENTER, 1: pcbnew.GR_TEXT_H_ALIGN_RIGHT}[just])
    if rot:
        t.SetTextAngleDegrees(rot)
    if layer == pcbnew.B_SilkS:
        t.SetMirrored(True)
    board.Add(t)


def zone(board, net, layer):
    z = pcbnew.ZONE(board)
    ls = pcbnew.LSET(); ls.AddLayer(layer); z.SetLayerSet(ls)  # SetLayer does not stick (AGENT_GUIDE 5)
    z.SetNet(net)
    z.SetLocalClearance(MM(0.25))
    z.SetMinThickness(MM(0.2))
    z.SetPadConnection(pcbnew.ZONE_CONNECTION_FULL)
    z.SetThermalReliefGap(MM(0.25))
    z.SetThermalReliefSpokeWidth(MM(0.3))
    z.SetIslandRemovalMode(pcbnew.ISLAND_REMOVAL_MODE_ALWAYS)
    ol = z.Outline()
    ol.NewOutline()
    for x, y in ((0.3, 0.3), (W - 0.3, 0.3), (W - 0.3, H - 0.3), (0.3, H - 0.3)):
        ol.Append(MM(x), MM(y))
    board.Add(z)


def gnd_via(board, net, x, y):
    v = pcbnew.PCB_VIA(board)
    v.SetPosition(pcbnew.VECTOR2I(MM(x), MM(y)))
    v.SetDrill(MM(0.3))
    v.SetWidth(pcbnew.F_Cu, MM(0.6))
    v.SetNet(net)
    board.Add(v)


def main():
    g = graphlib.load(os.path.join(WS, "run/state/circuit_graph.json"))
    padnets = graphlib.pad_nets(g)
    board = pcbnew.BOARD()
    board.SetCopperLayerCount(2)
    ds = board.GetDesignSettings()
    ds.m_TrackMinWidth = MM(0.15)
    ds.m_ViasMinSize = MM(0.5)
    ds.m_MinThroughDrill = MM(0.3)
    ds.m_CopperEdgeClearance = MM(0.3)
    ds.m_MinClearance = MM(0.15)
    nc = ds.m_NetSettings.GetDefaultNetclass()
    nc.SetClearance(MM(0.15))
    nc.SetTrackWidth(MM(0.25))
    nc.SetViaDiameter(MM(0.6))
    nc.SetViaDrill(MM(0.3))
    nets = {}
    for n in graphlib.net_names(g):
        ni = pcbnew.NETINFO_ITEM(board, n)
        board.Add(ni)
        nets[n] = ni
    # outline: rectangle with 1 mm corner radius
    r = 1.0
    segs = [((r, 0), (W - r, 0)), ((W, r), (W, H - r)), ((W - r, H), (r, H)), ((0, H - r), (0, r))]
    for (x0, y0), (x1, y1) in segs:
        s = pcbnew.PCB_SHAPE(board)
        s.SetShape(pcbnew.SHAPE_T_SEGMENT)
        s.SetStart(pcbnew.VECTOR2I(MM(x0), MM(y0)))
        s.SetEnd(pcbnew.VECTOR2I(MM(x1), MM(y1)))
        s.SetLayer(pcbnew.Edge_Cuts)
        s.SetWidth(MM(0.1))
        board.Add(s)
    for cx, cy, a0 in ((r, r, 180), (W - r, r, 270), (W - r, H - r, 0), (r, H - r, 90)):
        s = pcbnew.PCB_SHAPE(board)
        s.SetShape(pcbnew.SHAPE_T_ARC)
        s.SetCenter(pcbnew.VECTOR2I(MM(cx), MM(cy)))
        import math
        s.SetStart(pcbnew.VECTOR2I(MM(cx + r * math.cos(math.radians(a0))), MM(cy + r * math.sin(math.radians(a0)))))
        s.SetArcAngleAndEnd(pcbnew.EDA_ANGLE(90, pcbnew.DEGREES_T), True)
        s.SetLayer(pcbnew.Edge_Cuts)
        s.SetWidth(MM(0.1))
        board.Add(s)
    comps = graphlib.components(g)
    for ref, c in comps.items():
        fp = load_fp(c["footprint"])
        fp.SetReference(ref)
        fp.SetValue(c.get("value", ""))
        x, y, rot = PLACE[ref]
        board.Add(fp)
        fp.SetPosition(pcbnew.VECTOR2I(MM(x), MM(y)))
        fp.SetOrientationDegrees(rot)
        for p in fp.Pads():
            n = padnets.get(ref, {}).get(p.GetNumber())
            if n:
                p.SetNet(nets[n])
        for k in ("LCSC", "MPN"):
            if c.get(k.lower()):
                fp.SetField(k, c[k.lower()])
                fp.GetField(k).SetVisible(False)
        fp.Reference().SetVisible(False)  # dense board: labels below say what matters
    # silkscreen
    for i, name in enumerate(HEADER):
        text(board, name, PLACE["J2"][0] + i * 2.54, PLACE["J2"][1] - 4.6, 0.8, pcbnew.F_SilkS, rot=90)
    text(board, "ROLL", PLACE["SW1"][0], PLACE["SW1"][1] + 4.0, 1.0)
    text(board, "SWD", 8.0, 33.0, 0.8)
    text(board, "DICE", 14.0, 23.6, 1.2, pcbnew.B_SilkS)
    text(board, "STM32G030", 14.0, 25.6, 0.8, pcbnew.B_SilkS)
    # ground vias beside the chips' and capacitors' ground pads: the two pours joined where the currents return
    for x, y in GND_VIAS:
        gnd_via(board, nets["GND"], x, y)
    # GND planes on both layers (filled in a separate process: refill_zones.py)
    zone(board, nets["GND"], pcbnew.F_Cu)
    zone(board, nets["GND"], pcbnew.B_Cu)
    os.makedirs(os.path.join(WS, "project"), exist_ok=True)
    libs = sorted({c["footprint"].split(":")[0] for c in comps.values()})
    open(os.path.join(WS, "project", "fp-lib-table"), "w").write(
        "(fp_lib_table\n\t(version 7)\n" + "".join(
            f'\t(lib (name "{l}")(type "KiCad")(uri "${{KICAD10_FOOTPRINT_DIR}}/{l}.pretty")(options "")(descr ""))\n'
            for l in libs) + ")\n")
    out = os.path.join(WS, "project", "board.kicad_pcb")
    pcbnew.SaveBoard(out, board)
    pro = out[:-len(".kicad_pcb")] + ".kicad_pro"
    print("project file:", os.path.exists(pro))
    for ref in ("J1", "U1", "J2"):
        fp = board.FindFootprintByReference(ref)
        print(ref, [(p.GetNumber(), round(pcbnew.ToMM(p.GetPosition().x), 2), round(pcbnew.ToMM(p.GetPosition().y), 2))
                    for p in fp.Pads()][:16])
    print(f"BUILD_PCB_OK {len(comps)} parts")


if __name__ == "__main__":
    main()
