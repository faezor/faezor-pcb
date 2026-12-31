#!/usr/bin/env python3
"""Placement + planes of the USB-C to UART adapter (KiCad python; run from the board's workspace):
  cd $PCB_WS && $KPY run/build_pcb.py      -> project/board.kicad_pcb (+ .kicad_pro), zones unfilled
Pad nets come from run/state/circuit_graph.json. Then: refill_zones.py, copy to run/state/board_prerouting.*.

Floorplan (mm, origin top-left, y down; board 36 x 22, parts on top only):
  USB-C at the left edge (opening flush with x = 0) -> fuse / ESD / CC resistors -> CH340C in the middle,
  LDO and its caps in the top band, LEDs in the bottom band, the 1x8 header along the right edge.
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
W, H = 36.0, 22.0
MM = pcbnew.FromMM

# ref: (x, y, rotation deg) - footprint origin
PLACE = {
    "J1": (3.65, 11.0, 270),    # HRO TYPE-C-31-M-12: body y -3.65..3.65, opening at +y -> faces -x, front flush with x=0
    "R1": (10.4, 7.6, 0),       # CC1 pull-down
    "R2": (10.4, 14.4, 0),      # CC2 pull-down
    "U3": (12.6, 11.0, 0),      # USBLC6: pins 1-3 (left) toward USB, 6-4 (right) toward the CH340C
    "F1": (11.6, 2.6, 0),       # VBUS -> +5V
    "C1": (11.8, 5.2, 180),     # +5V bulk 4.7 uF
    "U2": (17.6, 3.0, 0),       # RT9013: VIN/GND/EN left, VOUT right
    "C2": (14.8, 3.0, 90),      # LDO input 1 uF
    "C3": (20.4, 2.6, 90),      # LDO output 10 uF
    "C4": (16.2, 11.0, 0),      # U3's VBUS pin (5): pad 1 right beside it, between the D+ and D- tracks
    "U1": (23.0, 11.0, 270),    # CH340C: pins 8..1 along the top (UD+/UD- left of centre), 9..16 along the bottom
    "C6": (23.64, 5.57, 90),    # V3 (pin 4): pad 1 right above the pin
    "C5": (27.44, 16.45, 270),  # VCC (pin 16): pad 1 right below the pin
    "R5": (14.0, 17.4, 0), "D1": (14.0, 19.3, 0),   # PWR
    "R3": (18.0, 17.4, 0), "D2": (18.0, 19.3, 0),   # TX
    "R4": (22.0, 17.4, 0), "D3": (22.0, 19.3, 0),   # RX
    "J2": (34.0, 11.0 - 3.5 * 2.54, 0),             # 1x8 header, pin 1 at the top
}
GND_VIAS = [(18.9, 3.0), (25.2, 4.8), (29.0, 8.5), (28.9, 17.2), (12.4, 20.7), (8.6, 3.6), (8.6, 18.4)]
HEADER = ["GND", "5V", "3V3", "TXD", "RXD", "DTR", "RTS", "CTS"]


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
    # silkscreen: header pin names on both sides, LED names, title
    for i, name in enumerate(HEADER):
        y = PLACE["J2"][1] + i * 2.54
        text(board, name, 32.6, y, 0.8, pcbnew.F_SilkS, just=1)
        text(board, name, 32.6, y, 0.8, pcbnew.B_SilkS, just=-1)  # mirrored: reads right-to-left from the front
    for ref, lab in (("D1", "PWR"), ("D2", "TX"), ("D3", "RX")):
        x, y, _ = PLACE[ref]
        text(board, lab, x, y + 1.6, 0.8)
    text(board, "USB-UART 3.3V", 21.6, 6.8, 1.2, pcbnew.B_SilkS)
    text(board, "CH340C", 21.6, 8.8, 1.0, pcbnew.B_SilkS)
    text(board, "TXD=out RXD=in", 18.0, 15.4, 0.8, pcbnew.B_SilkS)
    # the ESD diode's ground: a via between its pad columns, straight into the bottom plane (the D+/D- tracks
    # enclose its pad on top - found by the first routing run: an unconnected top-layer GND island)
    u3 = board.FindFootprintByReference("U3")
    pad = next(p for p in u3.Pads() if p.GetNumber() == "2")
    vx, vy = PLACE["U3"][0], PLACE["U3"][1]
    gnd_via(board, nets["GND"], vx, vy)
    t = pcbnew.PCB_TRACK(board)
    t.SetStart(pad.GetPosition())
    t.SetEnd(pcbnew.VECTOR2I(MM(vx), MM(vy)))
    t.SetWidth(MM(0.4))
    t.SetLayer(pcbnew.F_Cu)
    t.SetNet(nets["GND"])
    board.Add(t)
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
    for ref in ("J1", "U1", "U3"):
        fp = board.FindFootprintByReference(ref)
        print(ref, [(p.GetNumber(), round(pcbnew.ToMM(p.GetPosition().x), 2), round(pcbnew.ToMM(p.GetPosition().y), 2))
                    for p in fp.Pads()][:16])
    print(f"BUILD_PCB_OK {len(comps)} parts")


if __name__ == "__main__":
    main()
