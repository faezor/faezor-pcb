# 4D imaging radar (four 60 GHz radar chips, FPGA, USB 3)

Four TI IWR6843AOP radar chips with their antennas in the package share one 40 MHz clock and one trigger. An AMD Artix-7
FPGA collects their raw data over 16 LVDS pairs, holds it in 256 MB of DDR3L and sends it to a PC over USB 3. The board
also has a camera connector, a motion sensor, CAN and 100BASE-T1 Ethernet. It is made for experiments with the phase
between radar chips.

96 x 115 mm, ten layers, 911 placed parts on both sides, 562 nets, routed with [pcbr](../../docs/pcbr.md).

## Status

- Two boards were ordered from JLCPCB with parts fitted in December 2026. **Nothing has been measured on hardware yet.**
- There is no FPGA design and no radar firmware here. The board does nothing until you write both.
- Checked with KiCad 10 and `bin/check` on 2026-12-30, results in `run/out/check_summary.jsonl`: no open net;
  netlist = schematic = board; voltages, currents and heat; pair lengths and widths; JLCPCB's placement.
- KiCad's DRC reports 120 overlapping courtyards and nothing else. The parts themselves keep at least JLCPCB's spacing.
  The other waived findings are in `erc.yaml`, each with its reason.
- The Gerbers here are the ones the two boards were ordered with.
- One label overlaps another on the schematic sheet of flash chip U27.

## Order it

Everything is in `run/out/`:

| file | what for |
|---|---|
| `gerbers_jlcpcb.zip` | the board itself: upload it as the Gerber file |
| `bom_jlc.csv` | the parts list for JLCPCB's assembly, with LCSC part numbers |
| `cpl_jlc.csv` | where each part goes (pick and place), rotations corrected for JLC's footprints |
| `bom_full.csv` | the same parts with manufacturers and part numbers, for other suppliers |
| `schematic.pdf`, `render_*.png`, `board.glb` | to look at |

Settings on JLCPCB's order form:

| setting | value |
|---|---|
| layers, thickness | 10, 1.6 mm |
| stackup | **JLC101611-1080** (the track widths are computed for it) |
| copper | outer 1 oz, inner 1 oz |
| via covering | **Epoxy filled & capped**, all vias: there are vias in the pads and balls |
| impedance control | No requirement |
| assembly | Standard, both sides |

JLCPCB's stock changes, and some of these parts run out. Look at the parts list before you pay. Not on the parts list:
one stick-on heat sink per radar chip (Same Sky HSB01-080808, 8.5 x 8.5 mm) with thermal tape, on the bare copper square
behind the chip.

## Limits

- **Supply 9 to 24 V, 12 V nominal, from a bench supply.** Not for a 24 V vehicle: its voltage goes above what the
  input protection takes. The sum of all peak loads is about 4.4 A at 9 V; the fuse is 6 A.
- **The radar chips get hot**: about 1.75 W each, and the heat leaves only through the back. With the heat sinks the
  estimate is 95 °C inside the chip at 40 °C ambient, without them 145 °C. The limit is 105 °C.
- TI calls the chip's LVDS output a debug interface, not one for products.
- Whether the four chips stay coherent well enough to work as one array is what the board is there to find out.

## Connectors

| connector | what |
|---|---|
| J1, lever terminals | 1 supply +, 2 GND, 3 CAN L, 4 CAN H, 5 T1 N, 6 T1 P |
| J7, USB-C | USB 3 data to the PC; the board takes no power from it |
| J11, 24-pin flex | ESP32-type camera modules with 2.8 V I/O and 1.5 V core (OV5640), contacts towards the board; module pin 1 is the pad marked 1 |
| J10, 2 x 12, 1.27 mm | FPGA JTAG: 3 TMS, 5 TCK, 7 TDO, 8 TDI, 1 VTREF (3.3 V). 9 reset, 11 - 16 six FPGA pins of bank 13 (13 / 14 and 15 / 16 meant as UARTs), 23 / 24 second supply input (11 to 16 V, 1.5 A), GND on 4, 6, 10, 18, 21, 22 |

## Radar geometry

Seen from the antenna side, x to the right, y up, in mm, x = 0 on the middle of the board's neck:

| chip | part | centre (x, y) | turned by |
|---|---|---|---|
| 1 | U8 | -15.5, 20 | 0° |
| 2 | U13 | -12.5, 0 | 180° |
| 3 | U18 | 15.5, 22 | 180° |
| 4 | U23 | 12.5, 3 | 0° |

A turned chip inverts what it sends and what it receives. A pair between a turned and a normal chip is therefore
inverted in both directions, a pair between two chips of the same orientation is not. TI's own inversion inside every
chip comes on top (RX1 and RX3 against RX2 and RX4, SWRU546E figure 4-8). The processing has to correct both.

## For the FPGA design

`fpga/` has the pins: `fpga_pins.csv` (every signal with ball, bank and I/O standard), `lvds_bank15.xdc`,
`camera_bank13.xdc` and `ddr_mig.xdc` for Vivado. Rules the logic has to keep:

1. `R1_NRESET` to `R4_NRESET`: pull low or release, never drive high (they are wired with the converters' power-good).
2. `R1_WARM_RESET` to `R4_WARM_RESET`: leave undriven. TI erratum MSS#41: a warm reset can hang the boot ROM.
3. The straps (each chip's SOP0 to SOP2, `FT_GPIO0`, `FT_GPIO1`) stay inputs without pull-ups after configuration.
4. Ten of the 16 LVDS pairs are swapped P / N at the FPGA (`lvds_inverted.csv`): invert them in the logic.
5. Memory: MIG with `INTERNAL_VREF`, at most 800 Mb/s; its 100 MHz clock comes in single-ended on ball H4.
6. Trigger (`SYNC_IN`): longer than 25 ns and shorter than 4 us, 150 to 300 us after the end of the previous frame.
   Each chip has its own line, and its `FRAME_START` comes back to the FPGA.
7. Never put 3.3 V on a radar chip's pins while that chip's I/O supply is off.
8. Camera lines `CAM_SIOC`, `CAM_SIOD`, `CAM_RESET`, `CAM_PWDN`: pull low or release, never drive high.

## Files

| path | what |
|---|---|
| `project/` | the KiCad 10 project: 42 schematic sheets, board, symbols, footprints, 3D bodies |
| `run/state/circuit_graph.json` | the netlist the schematic and the board come from |
| `specs/*.yaml` | what each part's datasheet allows and asks for; the checks read them |
| `erc.yaml` | rails, loads, the current of every supply path, waived findings with reasons |
| `run/routes.yaml` | routing settings (pcbr): stackup, pairs, length and delay groups |
| `run/field_check.json` | voltage drop and heat of every supply path from a field solve of this board file |
| `run/delays.md` | the delay of every memory and radar line, board plus FPGA package |
| `run/annotations.yaml` | the board's parts in plain words, for the 3D view |
| `gen/models3d.py` | draws the 3D bodies KiCad's library does not have |
| `fpga/` | FPGA pins and constraints (above) |
| `run/out/` | order files (above), schematic, renders, 3D model, the checks' reports |

The scripts that placed the parts and generated the netlist are not included, so this board cannot be rebuilt from
scratch the way the other two examples can. It can be changed in KiCad, routed again with pcbr and checked again with
`tools/release.sh examples/imaging-radar`. After a change to the copper, `run/field_check.json` no longer fits, and that
check fails until the paths are solved again.
