#!/usr/bin/env python3
"""Netlist as code for the USB-C to UART adapter (CH340C, 3.3 V I/O).

Writes run/state/circuit_graph.json (the only netlist), project/usbuart.kicad_sym, project/board.kicad_sch
(+ sym-lib-table) and installs the board's part specs (specs/*.yaml) into the workbench's specs/parts/ (on
faezor.ai only the board folder is kept between runs, so a board carries its own specs; in the repo the same
files are committed in specs/parts/ too).
  python3 examples/usb-uart/gen/build.py        (or boards/<b>/gen/build.py: the board folder two levels down)
"""
import json, os, shutil, sys

import yaml

B = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WB = os.path.dirname(os.path.dirname(B))
sys.path.insert(0, os.path.join(WB, "tools"))
import schgen, symgen  # noqa: E402

LIB = "usbuart"

# ---------------------------------------------------------------- parts
# ref, symbol, value, footprint, lcsc, mpn, manufacturer
R0603 = "Resistor_SMD:R_0603_1608Metric"
C0603 = "Capacitor_SMD:C_0603_1608Metric"
LED0603 = "LED_SMD:LED_0603_1608Metric"
COMPONENTS = [
    ("J1", "TYPE-C-31-M-12", "USB-C", "Connector_USB:USB_C_Receptacle_HRO_TYPE-C-31-M-12", "C165948", "TYPE-C-31-M-12", "Korean Hroparts Elec"),
    ("F1", "Fuse", "0.75A PTC", "Fuse:Fuse_1206_3216Metric", "C70078", "nSMD075", "BHFUSE"),
    ("U3", "USBLC6-2SC6", "USBLC6-2SC6", "Package_TO_SOT_SMD:SOT-23-6", "C7519", "USBLC6-2SC6", "STMicroelectronics"),
    ("U1", "CH340C", "CH340C", "Package_SO:SOIC-16_3.9x9.9mm_P1.27mm", "C84681", "CH340C", "WCH"),
    ("U2", "RT9013-33GB", "RT9013-33GB", "Package_TO_SOT_SMD:SOT-23-5", "C47773", "RT9013-33GB", "Richtek"),
    ("J2", "Conn_01x08", "UART 1x8", "Connector_PinHeader_2.54mm:PinHeader_1x08_P2.54mm_Vertical", "C492407", "PZ254V-11-08P", "XFCN"),
    ("R1", "R", "5.1k", R0603, "C23186", "0603WAF5101T5E", "UNI-ROYAL"),
    ("R2", "R", "5.1k", R0603, "C23186", "0603WAF5101T5E", "UNI-ROYAL"),
    ("R3", "R", "1k", R0603, "C21190", "0603WAF1001T5E", "UNI-ROYAL"),
    ("R4", "R", "1k", R0603, "C21190", "0603WAF1001T5E", "UNI-ROYAL"),
    ("R5", "R", "1k", R0603, "C21190", "0603WAF1001T5E", "UNI-ROYAL"),
    # VBUS bulk after the fuse: 4.7 uF + C2's 1 uF = 5.7 uF, under USB 2.0's 10 uF limit for a device's VBUS
    ("C1", "C", "4.7uF", C0603, "C19666", "CL10A475KO8NNNC", "Samsung"),
    ("C2", "C", "1uF", C0603, "C15849", "CL10A105KB8NNNC", "Samsung"),
    ("C3", "C", "10uF", C0603, "C19702", "CL10A106KP8NNNC", "Samsung"),
    ("C4", "C", "100nF", C0603, "C14663", "CC0603KRX7R9BB104", "YAGEO"),
    ("C5", "C", "100nF", C0603, "C14663", "CC0603KRX7R9BB104", "YAGEO"),
    ("C6", "C", "100nF", C0603, "C14663", "CC0603KRX7R9BB104", "YAGEO"),
    ("D1", "LED", "green", LED0603, "C12624", "KT-0603G", "Hubei KENTO"),
    ("D2", "LED", "red", LED0603, "C2286", "KT-0603R", "Hubei KENTO"),
    ("D3", "LED", "red", LED0603, "C2286", "KT-0603R", "Hubei KENTO"),
]

# ---------------------------------------------------------------- nets
NETS = {
    "GND": ["J1.A1", "J1.A12", "J1.B1", "J1.B12", "J1.SH", "U3.2", "U1.1", "U2.2", "J2.1",
            "C1.2", "C2.2", "C3.2", "C4.2", "C5.2", "C6.2", "R1.2", "R2.2", "D1.1"],
    "VBUS": ["J1.A4", "J1.A9", "J1.B4", "J1.B9", "F1.1", "U3.5", "C4.1"],
    "+5V": ["F1.2", "U2.1", "U2.3", "C1.1", "C2.1", "J2.2", "R5.1"],
    "+3V3": ["U2.5", "C3.1", "U1.16", "U1.4", "C5.1", "C6.1", "J2.3", "R3.1", "R4.1"],
    "CC1": ["J1.A5", "R1.1"],
    "CC2": ["J1.B5", "R2.1"],
    "USB_DP": ["J1.A6", "J1.B6", "U3.1", "U3.6", "U1.5"],
    "USB_DN": ["J1.A7", "J1.B7", "U3.3", "U3.4", "U1.6"],
    "TXD": ["U1.2", "J2.4", "D2.1"],
    "RXD": ["U1.3", "J2.5", "D3.1"],
    "DTR": ["U1.13", "J2.6"],
    "RTS": ["U1.14", "J2.7"],
    "CTS": ["U1.9", "J2.8"],
    "LED_PWR": ["R5.2", "D1.2"],
    "LED_TX": ["R3.2", "D2.2"],
    "LED_RX": ["R4.2", "D3.2"],
}
NO_CONNECTS = ["J1.A8", "J1.B8", "U1.7", "U1.8", "U1.10", "U1.11", "U1.12", "U1.15", "U2.4"]

# decoupling / support parts and the pin they serve (placement + loopcheck read this)
ANCHORS = {"C5": "U1.16", "C6": "U1.4", "C4": "U3.5", "C2": "U2.1", "C3": "U2.5", "C1": "F1.2",
           "R1": "J1.A5", "R2": "J1.B5"}


def spec_symbol(path, name, ref, fp, left, right):
    """symbol from a spec's pin table: pins on the left / right by pin number"""
    s = yaml.safe_load(open(path))
    pins = {str(k): v for k, v in s["pins"].items()}
    typ = {"supply": "power_in", "ground": "power_in", "supply_out": "power_out", "input": "input",
           "output": "output", "io": "bidirectional", "bus": "bidirectional", "nc": "no_connect"}
    mk = lambda nums: [{"num": n, "name": pins[n]["name"], "type": typ.get(pins[n]["type"], "passive")} for n in nums]  # noqa: E731
    return {"name": name, "ref": ref, "footprint": fp, "units": [{"name": name, "left": mk(left), "right": mk(right)}]}


def main():
    sp = os.path.join(B, "specs")
    for f in sorted(os.listdir(sp)):  # the board's specs into the workbench (specs/ is not kept with the board)
        shutil.copy(os.path.join(sp, f), os.path.join(WB, "specs", "parts", f))
    fp = {c[0]: c[3] for c in COMPONENTS}
    parts = [
        spec_symbol(f"{sp}/CH340C.yaml", "CH340C", "U", fp["U1"],
                    ["16", "4", "5", "6", "1"], ["2", "3", "13", "14", "9", "8", "10", "11", "12", "15", "7"]),
        spec_symbol(f"{sp}/USBLC6-2SC6.yaml", "USBLC6-2SC6", "U", fp["U3"], ["1", "6", "5"], ["3", "4", "2"]),
        spec_symbol(f"{sp}/RT9013-33.yaml", "RT9013-33GB", "U", fp["U2"], ["1", "3", "4"], ["5", "2"]),
        spec_symbol(f"{sp}/TYPE-C-31-M-12.yaml", "TYPE-C-31-M-12", "J", fp["J1"],
                    ["A4", "A9", "B4", "B9", "A5", "B5", "A8", "B8"],
                    ["A6", "B6", "A7", "B7", "A1", "A12", "B1", "B12", "SH"]),
        spec_symbol(f"{sp}/Header-1x08.yaml", "Conn_01x08", "J", fp["J2"], [], [str(i) for i in range(1, 9)]),
        symgen.two_pin("R", "R"), symgen.two_pin("C", "C"), symgen.two_pin("Fuse", "F"),
        {"name": "LED", "ref": "D", "units": [{"name": "LED", "left": [{"num": "2", "name": "A", "type": "passive"}],
                                                "right": [{"num": "1", "name": "K", "type": "passive"}]}]},
    ]
    comps = [{"ref": r, "lib_id": f"{LIB}:{sym}", "value": v, "footprint": f, "lcsc": lc, "mpn": mpn,
              "manufacturer": man} for r, sym, v, f, lc, mpn, man in COMPONENTS]
    seen = {}
    for n, pins in NETS.items():
        for p in pins:
            assert p not in seen, f"{p} on {seen[p]} and {n}"
            seen[p] = n
    graph = {"board": "usb-uart", "components": comps,
             "nets": [{"name": n, "pins": pins} for n, pins in NETS.items()],
             "no_connects": NO_CONNECTS, "anchors": ANCHORS}
    os.makedirs(os.path.join(B, "run", "state"), exist_ok=True)
    os.makedirs(os.path.join(B, "project"), exist_ok=True)
    json.dump(graph, open(os.path.join(B, "run", "state", "circuit_graph.json"), "w"), indent=1)
    open(os.path.join(B, "project", f"{LIB}.kicad_sym"), "w").write(symgen.library(parts))
    open(os.path.join(B, "project", "sym-lib-table"), "w").write(
        f'(sym_lib_table\n\t(version 7)\n\t(lib (name "{LIB}")(type "KiCad")(uri "${{KIPRJMOD}}/{LIB}.kicad_sym")(options "")(descr ""))\n)\n')
    schgen.write(os.path.join(B, "project", "board.kicad_sch"), graph, parts, lib=LIB, project="board",
                 title="USB-C to UART adapter (CH340C)")
    print(f"BUILD_OK {len(comps)} parts, {len(NETS)} nets")


if __name__ == "__main__":
    main()
