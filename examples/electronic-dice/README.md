# Electronic dice (USB-C, 7 LEDs, one button)

A pocket dice: press the button and the seven LEDs show a random number from 1 to 6 as a dice face. Powered from any
USB-C port or charger (5 V only, no data). 52 x 36 mm, 2 layers, all parts on top, built with the pcb-workbench tools
(netlist as code `gen/build.py`, placement `run/build_pcb.py`, automatic routing, `bin/check` gate).

## Requirements as understood and defaults chosen

The request was "an LED cube, pressing a small button chooses a number at random between 1-6, USB-C". I read "cube" as
a **dice**: the numbers are shown as the usual dice pattern.

| item | choice |
|---|---|
| display | 7 red 0603 LEDs in a 3x3 dice layout, one 330 ohm resistor each (about 4 mA per LED) |
| controller | STM32G030F6P6 (TSSOP-20, JLC C529330), 3.3 V, internal oscillator, no crystal |
| input | one 5.1 mm tact switch (TS-1187A, "ROLL"), PB3 to GND, use the internal pull-up |
| power | USB-C receptacle, 5.1 k CC pull-downs (sink, 5 V), RT9013-33 LDO to 3.3 V; USB data pins unused |
| programming | 4-pin 2.54 mm SWD header: GND, SWCLK, SWDIO, NRST (ST-Link / any SWD probe). **The chip comes blank: you must flash firmware** (JLC cannot preload it) |
| board | 52 x 36 mm, 2 layers, JLCPCB |

### LED groups (4 GPIOs drive 7 LEDs)

The seven dice positions need only four independent signals because a dice face is symmetric:

| group | GPIO (pin) | LEDs | 
|---|---|---|
| C | PA0 (7) | centre (D4) |
| A | PA1 (8) | top-left D1 + bottom-right D7 |
| B | PA2 (9) | top-right D2 + bottom-left D6 |
| S | PA3 (10) | middle-left D3 + middle-right D5 |

Faces: 1 = C, 2 = A, 3 = A+C, 4 = A+B, 5 = A+B+C, 6 = A+B+S. Button: PB3 (pin 20), active low.
Firmware hint: seed the random number from a free-running timer sampled at the press (or the ADC noise), play a short
roll animation, then show the face. PB3 is not an SWD pin; SWDIO = PA13, SWCLK = PA14.

### Current

Whole board about 30 mA with all 7 LEDs lit; nothing is drawn out of the board through the connectors.

## Order it

Everything is in `run/out/`, made from this version of the board:

| file | what for |
|---|---|
| `gerbers_jlcpcb.zip` | the board itself: upload it as the Gerber file (the same files unpacked: `gerbers/`) |
| `bom_jlc.csv` | the parts list for JLCPCB's assembly, with LCSC part numbers |
| `cpl_jlc.csv` | where each part goes (pick and place), rotations corrected for JLC's footprints |
| `bom_full.csv` | the same parts with manufacturers and part numbers, for other suppliers |
| `schematic.pdf`, `render_*.png`, `board.glb` | to look at |

## Files

| path | what |
|---|---|
| `gen/build.py` | the netlist as code -> `run/state/circuit_graph.json`, symbols, the schematic |
| `specs/*.yaml` | what each part's datasheet allows and asks for; the checks read them |
| `erc.yaml` | board facts for the checks: ambient, the USB rail, LED current |
| `run/build_pcb.py` | placement, outline, silkscreen, ground pours |
| `run/routes.yaml` | routing settings (pcbr) |
| `run/annotations.yaml` | the board's parts in plain words, for the schematic and the 3D view |
| `run/rebuild.sh` | the whole board from these files |
| `project/` | the generated KiCad 10 project |
| `run/out/` | order files (above), schematic, renders, 3D model, the gate's reports |

Rebuild it with `tools/ws.sh run examples/electronic-dice 'bash $PCB_WS/run/rebuild.sh all r1'`, then
`tools/release.sh examples/electronic-dice` for the order files and the checks.

## Status

Routed with pcbr and checked with KiCad 10.0.8 on 2026-12-30:

- 52 x 36 mm, 2 layers, 27 parts on top, 20 nets.
- Routing: 20 of 20 nets, 211 mm of track, 17 vias (8 of them placed ground vias); KiCad DRC 0 errors, 0 unconnected.
- `bin/check`: **CHECK_OK** (`run/out/check_summary.jsonl`): voltages and heat (regulator 63 °C, microcontroller 52 °C
  at 40 °C ambient), parts against their datasheets, netlist = schematic = PCB, JLC's placement and stock, 3D models.
- Warnings: USB may reach 5.5 V and the regulator's absolute maximum is 6 V, so a surge on the cable has little room; the
  USB-C footprint's silkscreen line runs past the board edge (the connector overhangs it).
- Not done: this version has not been built and tested as hardware, and there is no firmware for it here.
