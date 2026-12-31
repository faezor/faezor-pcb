# USB-C to UART adapter (CH340C, 3.3 V) - example board

A small USB-to-serial adapter: plug it into a computer with a USB-C cable and it shows up as a serial port
(COM port on Windows, `/dev/ttyUSB0` on Linux); its header talks 3.3 V UART to a microcontroller, a Raspberry Pi, a
router console. Built end to end with the workbench's tools - netlist as code, scripted placement, automatic routing,
the `bin/check` gate, `tools/release.sh` - with no hand edits of the KiCad files.

It is a reference for how a board is laid out and which tools build it, not a template: every board is designed from
its own requirements.

## What it is

| item | choice | why |
|---|---|---|
| USB side | USB-C receptacle (HRO TYPE-C-31-M-12), USB 2.0 full speed, 5.1 kΩ CC pull-downs | works with C-to-C and A-to-C cables |
| bridge chip | WCH CH340C (SOP-16) | internal clock (no crystal), drivers built into Windows 10+, Linux, macOS; JLC basic stock |
| logic level | **3.3 V** (the CH340C runs from 3.3 V) | its 5 V tolerant I/O is guaranteed only for some lots: never drive RXD / CTS with 5 V |
| 3.3 V supply | RT9013-33 LDO (SOT-23-5) | **3V3 pin: up to 80 mA for the target** (below) |
| protection | USBLC6-2SC6 ESD on D+/D-/VBUS, 0.75 A resettable fuse (PTC) on VBUS | a short on the header does not hurt the computer's port |
| VBUS capacitance | 100 nF at the ESD chip, 4.7 µF + 1 µF after the fuse | USB 2.0 allows at most 10 µF on a device's VBUS |
| header | 1x8 2.54 mm: **GND, 5V, 3V3, TXD, RXD, DTR, RTS, CTS** | names on both sides of the board |
| LEDs | PWR (green, 5 V), TX and RX (red, lit while the line is low) | |
| board | 36 x 22 mm, 2 layers, 1.6 mm, JLCPCB, parts on top | |

TXD is the adapter's output: connect it to the target's RX, RXD to the target's TX, and GND always.

### How much current the header pins can supply

- **3V3: 80 mA** (declared in `erc.yaml` `connector_loads`). The RT9013 is rated 500 mA, but in SOT-23-5
  (θJA 250 °C/W) it can only shed (125 - 50) °C / 250 °C/W = 0.3 W at 50 °C ambient: with up to 5.5 V in and 3.3 V
  out that is about 130 mA in total (about 175 mA at 5.0 V in), of which the board itself uses about 15 mA. 80 mA
  leaves a margin (the regulator's junction stays near 100 °C). verc reports it under "Power out through connectors".
  For a target that needs more (an ESP32 draws 300-500 mA peaks), power it from the 5V pin with its own regulator.
- **5V: 350 mA** - what a USB 2.0 port's 500 mA leaves after the 3V3 budget and the board, through the 0.75 A fuse.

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
| `gen/build.py` | the netlist as code: parts, nets, no-connects, which cap serves which pin -> `run/state/circuit_graph.json`, symbols, `project/board.kicad_sch` |
| `specs/*.yaml` | per-pin datasheet tables of every part (the voltage / power / thermal check reads them); copied into `specs/parts/` |
| `erc.yaml` | board facts for the checks: ambient, the external rail (VBUS), signal levels, LED currents, `connector_loads` |
| `run/build_pcb.py` | placement, outline, silkscreen, GND pours -> `project/board.kicad_pcb` |
| `run/routes.yaml` | routing settings (pcbr): grid, widths, the GND pours that yield to tracks |
| `run/cpl_rotfix.yaml` | rotations JLC's footprints need (found by `tools/cpl_check.py`) |
| `run/annotations.yaml` | the board's parts in plain words: the schematic's blocks (name, what it does, design notes) and the 3D view's markers |
| `run/rebuild.sh` | the whole board from these files |
| `project/` | the generated KiCad 10 project; the schematic is two A4 sheets (`board.kicad_sch` and `board-uart-header-and-status-lights.kicad_sch`) |
| `run/out/` | order files (above), `schematic.pdf`, renders, `board.glb`, the gate's `check_summary.jsonl` and `verc_report.md` |

## Rebuild

In a job container (`/opt/pcbw`, the board as `boards/<b>`) or any workbench checkout with KiCad 10:

```
tools/ws.sh run boards/<b> 'bash $PCB_WS/run/rebuild.sh place'   # netlist, placement, placement checks
# route: the MCP route_board(<b>, 'r1'), or: tools/ws.sh run boards/<b> 'bash $PCB_WS/run/rebuild.sh all r1'
bin/check boards/<b>                                                # the gate: CHECK_OK
tools/release.sh boards/<b>                                         # order files, renders, GLB, gate
```

## Status

Routed with pcbr and checked with KiCad 10.0.8 on 2026-12-30:

- 36 x 22 mm, 2 layers, 20 parts on top (1 through-hole header), 16 nets.
- Routing: 16 of 16 nets, 217 mm of track, 18 vias (8 of them placed ground vias); KiCad DRC 0 errors, 0 unconnected. The
  router takes about 3 seconds. This run was picked from 36: both USB data lines go connector -> ESD chip -> CH340C on
  the top layer without a via (11.3 and 12.5 mm).
- `bin/check`: **CHECK_OK** (`run/out/check_summary.jsonl`):
  - voltage / power / thermal (verc): 0 errors, 0 warnings; the regulator at the 3V3 budget: 209 mW, junction 102 °C
    at 50 °C ambient and 5.5 V in (limit 125 °C); 442 mA from USB in the worst case (fuse 750 mA, port 500 mA);
  - every part but resistors, capacitors and the header against its datasheet: the quotes behind the limits and rules
    are in the PDFs (`tools/fetch_datasheet.py --fill` gets them; git keeps none);
  - netlist audit (graph = schematic = PCB), JLC stock;
  - JLC placement emulation: all 20 parts on JLC's own footprints; U1 (CH340C) is a land-pattern note - JLC's SOP-16
    pad rows sit 0.4 mm further out than KiCad's, every JLC pad centre still on its pad;
  - 3D models: every part has one, all from KiCad's library (the USB-C body is a similar connector's).
- Warnings only: the USB-C footprint's silkscreen line runs past the board edge (the connector overhangs it); two thermal
  values that the datasheets do not give are estimates (marked `unverified` in `specs/`).
- Not done: this version has not been built and tested as hardware.
