#!/usr/bin/env python3
"""Netlist as code for the USB-C electronic dice (STM32G030, 7 LEDs).

Writes run/state/circuit_graph.json (the only netlist), project/dice.kicad_sym, project/board.kicad_sch
(+ sym-lib-table) and installs the board's part specs (specs/*.yaml) into the workbench's specs/parts/ (a
board carries its own specs, so its folder is complete on its own).
  python3 examples/electronic-dice/gen/build.py        (or boards/<b>/gen/build.py: the board folder two levels down)
"""
import json, os, shutil, sys

import yaml

B = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WB = os.path.dirname(os.path.dirname(B))
sys.path.insert(0, os.path.join(WB, "tools"))
import schgen, symgen  # noqa: E402

LIB = "dice"

# ---------------------------------------------------------------- parts
R0603 = "Resistor_SMD:R_0603_1608Metric"
C0603 = "Capacitor_SMD:C_0603_1608Metric"
LED0603 = "LED_SMD:LED_0603_1608Metric"
COMPONENTS = [
    ("J1", "TYPE-C-31-M-12", "USB-C", "Connector_USB:USB_C_Receptacle_HRO_TYPE-C-31-M-12", "C165948", "TYPE-C-31-M-12", "Korean Hroparts Elec"),
    ("U1", "STM32G030F6P6", "STM32G030F6P6", "Package_SO:TSSOP-20_4.4x6.5mm_P0.65mm", "C529330", "STM32G030F6P6TR", "STMicroelectronics"),
    ("U2", "RT9013-33GB", "RT9013-33GB", "Package_TO_SOT_SMD:SOT-23-5", "C47773", "RT9013-33GB", "Richtek"),
    ("SW1", "TS-1187A", "ROLL", "Button_Switch_SMD:SW_Push_1P1T_XKB_TS-1187A", "C318884", "TS-1187A-B-A-B", "XKB Connectivity"),
    ("J2", "Conn_01x04", "SWD 1x4", "Connector_PinHeader_2.54mm:PinHeader_1x04_P2.54mm_Vertical", "C492403", "PZ254V-11-04P", "XFCN"),
    ("R1", "R", "5.1k", R0603, "C23186", "0603WAF5101T5E", "UNI-ROYAL"),
    ("R2", "R", "5.1k", R0603, "C23186", "0603WAF5101T5E", "UNI-ROYAL"),
    ("C1", "C", "4.7uF", C0603, "C19666", "CL10A475KO8NNNC", "Samsung"),
    ("C2", "C", "1uF", C0603, "C15849", "CL10A105KB8NNNC", "Samsung"),
    ("C3", "C", "10uF", C0603, "C19702", "CL10A106KP8NNNC", "Samsung"),
    ("C4", "C", "100nF", C0603, "C14663", "CC0603KRX7R9BB104", "YAGEO"),
    ("C5", "C", "100nF", C0603, "C14663", "CC0603KRX7R9BB104", "YAGEO"),
    ("C6", "C", "4.7uF", C0603, "C19666", "CL10A475KO8NNNC", "Samsung"),
]
# dice face, row by row: LED -> GPIO group. Groups: C = centre, A = one diagonal, B = the other, S = the two side LEDs.
# 1 = C   2 = A   3 = A+C   4 = A+B   5 = A+B+C   6 = A+B+S
FACE = [("D1", "A"), ("D2", "B"), ("D3", "S"), ("D4", "C"), ("D5", "S"), ("D6", "B"), ("D7", "A")]
for i, (d, grp) in enumerate(FACE):
    COMPONENTS.append((d, "LED", "red", LED0603, "C2286", "KT-0603R", "Hubei KENTO"))
    COMPONENTS.append((f"R{i + 3}", "R", "330", R0603, "C23138", "0603WAF3300T5E", "UNI-ROYAL"))

# ---------------------------------------------------------------- nets
NETS = {
    "GND": ["J1.A1", "J1.A12", "J1.B1", "J1.B12", "J1.SH", "U1.5", "U2.2", "J2.1", "SW1.2",
            "C1.2", "C2.2", "C3.2", "C4.2", "C5.2", "C6.2", "R1.2", "R2.2"] + [d + ".1" for d, _ in FACE],
    "VBUS": ["J1.A4", "J1.A9", "J1.B4", "J1.B9", "U2.1", "U2.3", "C1.1", "C2.1"],
    "+3V3": ["U2.5", "C3.1", "U1.4", "C5.1", "C6.1"],
    "CC1": ["J1.A5", "R1.1"],
    "CC2": ["J1.B5", "R2.1"],
    "BTN": ["U1.20", "SW1.1"],
    "NRST": ["U1.6", "J2.4", "C4.1"],
    "SWDIO": ["U1.18", "J2.3"],
    "SWCLK": ["U1.19", "J2.2"],
    "GPIO_C": ["U1.7"], "GPIO_A": ["U1.8"], "GPIO_B": ["U1.9"], "GPIO_S": ["U1.10"],
}
PIN = {"C": "GPIO_C", "A": "GPIO_A", "B": "GPIO_B", "S": "GPIO_S"}
for i, (d, grp) in enumerate(FACE):
    r = f"R{i + 3}"
    NETS[PIN[grp]].append(r + ".1")
    NETS[f"LED{i + 1}"] = [r + ".2", d + ".2"]
NO_CONNECTS = ["J1.A6", "J1.A7", "J1.A8", "J1.B6", "J1.B7", "J1.B8", "U2.4",
               "U1.1", "U1.2", "U1.3", "U1.11", "U1.12", "U1.13", "U1.14", "U1.15", "U1.16", "U1.17"]

ANCHORS = {"C5": "U1.4", "C6": "U1.4", "C4": "U1.6", "C1": "J1.A4", "C2": "U2.1", "C3": "U2.5", "R1": "J1.A5", "R2": "J1.B5"}
for i, (d, grp) in enumerate(FACE):
    ANCHORS[f"R{i + 3}"] = d + ".2"


def spec_symbol(path, name, ref, fp, left, right):
    s = yaml.safe_load(open(path))
    pins = {str(k): v for k, v in s["pins"].items()}
    typ = {"supply": "power_in", "ground": "power_in", "supply_out": "power_out", "input": "input",
           "output": "output", "io": "bidirectional", "bus": "bidirectional", "nc": "no_connect"}
    mk = lambda nums: [{"num": n, "name": pins[n]["name"], "type": typ.get(pins[n]["type"], "passive")} for n in nums]  # noqa: E731
    return {"name": name, "ref": ref, "footprint": fp, "units": [{"name": name, "left": mk(left), "right": mk(right)}]}


def main():
    sp = os.path.join(B, "specs")
    for f in sorted(os.listdir(sp)):
        shutil.copy(os.path.join(sp, f), os.path.join(WB, "specs", "parts", f))
    fp = {c[0]: c[3] for c in COMPONENTS}
    parts = [
        spec_symbol(f"{sp}/STM32G030F6P6.yaml", "STM32G030F6P6", "U", fp["U1"],
                    ["4", "5", "6", "18", "19", "20"], ["7", "8", "9", "10", "1", "2", "3", "11", "12", "13", "14", "15", "16", "17"]),
        spec_symbol(f"{sp}/RT9013-33.yaml", "RT9013-33GB", "U", fp["U2"], ["1", "3", "4"], ["5", "2"]),
        spec_symbol(f"{sp}/TYPE-C-31-M-12.yaml", "TYPE-C-31-M-12", "J", fp["J1"],
                    ["A4", "A9", "B4", "B9", "A5", "B5", "A6", "B6", "A7", "B7", "A8", "B8"],
                    ["A1", "A12", "B1", "B12", "SH"]),
        spec_symbol(f"{sp}/Header-1x04.yaml", "Conn_01x04", "J", fp["J2"], [], [str(i) for i in range(1, 5)]),
        spec_symbol(f"{sp}/TS-1187A.yaml", "TS-1187A", "SW", fp["SW1"], ["1"], ["2"]),
        symgen.two_pin("R", "R"), symgen.two_pin("C", "C"),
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
    graph = {"board": "electronic-dice", "components": comps,
             "nets": [{"name": n, "pins": pins} for n, pins in NETS.items()],
             "no_connects": NO_CONNECTS, "anchors": ANCHORS}
    os.makedirs(os.path.join(B, "run", "state"), exist_ok=True)
    os.makedirs(os.path.join(B, "project"), exist_ok=True)
    json.dump(graph, open(os.path.join(B, "run", "state", "circuit_graph.json"), "w"), indent=1)
    open(os.path.join(B, "project", f"{LIB}.kicad_sym"), "w").write(symgen.library(parts))
    open(os.path.join(B, "project", "sym-lib-table"), "w").write(
        f'(sym_lib_table\n\t(version 7)\n\t(lib (name "{LIB}")(type "KiCad")(uri "${{KIPRJMOD}}/{LIB}.kicad_sym")(options "")(descr ""))\n)\n')
    schgen.write(os.path.join(B, "project", "board.kicad_sch"), graph, parts, lib=LIB, project="board",
                 title="Electronic dice (STM32G030, 7 LEDs, USB-C)")
    print(f"BUILD_OK {len(comps)} parts, {len(NETS)} nets")


if __name__ == "__main__":
    main()
