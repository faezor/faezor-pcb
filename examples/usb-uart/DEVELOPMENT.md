# How this board came about

## Task

The request was only "a USB to UART converter"; the defaults chosen are in README.md: USB-C, CH340C, 3.3 V I/O, an
8-pin 2.54 mm header (GND/5V/3V3/TXD/RXD/DTR/RTS/CTS), LEDs, ESD protection and a PTC fuse, 2 layers, parts on top.
The first version came from a faezor.ai design run; a review of it fixed what is listed below and made it this
example.

## Decisions and why

- **CH340C** over CP2102N / FT232RL: internal oscillator (no crystal), SOP-16 (easy to inspect), about 0.60 USD,
  large JLC stock, drivers built into current Windows, Linux and macOS. Datasheet: WCH CH340 V3C (LCSC C84681).
- **3.3 V operation** (VCC = V3 = 3.3 V, datasheet 5.1): 5 V tolerant I/O is guaranteed only for lots starting with
  "4", which a JLC order cannot choose. A 5 V version would need VCC from USB 5 V and V3 on its own 100 nF cap - a
  different netlist, not a jumper.
- **RT9013-33** LDO (500 mA rating, 0.4 V dropout): enough for the CH340C (12 mA) with room for the target. Its real
  limit is heat, not the rating: SOT-23-5 at 250 °C/W sheds 0.3 W at 50 °C ambient, about 130 mA in total at 5.5 V in.
  The header's 3V3 pin is budgeted at 80 mA (`erc.yaml` `connector_loads`), so verc counts it in the regulator's
  thermal budget.
- **USBLC6-2SC6** on D+/D- with the VBUS reference; **nSMD075** PTC (0.75 A hold) between VBUS and the board's +5V,
  so a short on the header cannot overload the host's port for long.
- **VBUS capacitance** after the fuse: 4.7 µF + the LDO's 1 µF input cap = 5.7 µF; USB 2.0 allows a device at most
  10 µF on VBUS (inrush).
- CC1 / CC2: 5.1 kΩ pull-downs (USB-C sink, default USB power).
- LEDs: TX / RX from 3V3 through 1 kΩ onto the TXD / RXD lines (lit while the line is low, i.e. during traffic; about
  1.5 mA extra load on the target's TX); PWR (green) on +5V, about 2 mA.
- USB D+/D- are full speed (12 Mbit/s) and about 10 mm long: ordinary 0.25 mm tracks, no 90 Ω impedance control (on a
  1.6 mm 2-layer board that would need ~1.8 mm wide tracks; irrelevant at this speed and length).
- Footprints: KiCad 10's stock library; symbols generated from the part specs (`gen/build.py`).

## Flow (all scripted)

1. `gen/build.py` -> `run/state/circuit_graph.json` (the only netlist), `project/usbuart.kicad_sym`,
   `project/board.kicad_sch`; copies `specs/*.yaml` into the workbench's `specs/parts/`.
2. `run/build_pcb.py` -> placement from a floorplan (USB-C on the left edge -> fuse / ESD / CC resistors -> CH340C in
   the middle, LDO and caps in the top band, LEDs in the bottom band, header on the right), the outline (36 x 22 mm,
   1 mm corners), silkscreen, GND pours on both layers, the ESD diode's ground via.
3. `tools/refill_zones.py`, then the router's input `run/state/board_prerouting.kicad_pcb`.
4. Placement checks before routing: `tools/place_check.py` (decoupling distances pad edge to pad edge, regulator
   caps) and `tools/loopcheck.py`.
5. Routing: pcbr through `tools/pcbr_flow.sh` (the MCP `route_board`), `run/routes.yaml`; the routed board becomes
   `project/` (`promote_run`, which also sets the 3D models).
6. `bin/check` (the gate), `tools/release.sh` (order files, schematic, renders, GLB, the gate again).

## The review of 2026-12-30

- Routed again with the current pcbr. The old routing had tracks at odd angles and took D+ through two vias; now all
  tracks run at 0 / 45 / 90 degrees and D+ / D- stay on the top layer. It is longer (217 instead of 191 mm).
- 36 runs (12 seeds, via cost 3 / 5 / 10), all clean; 34 take both USB lines through the ESD chip's pads. Of those the
  one with no via in either line and the fewest vias is kept (`run/routes.yaml`, `pcbr:`).
- C4, 100 nF at the ESD chip's VBUS pin, as in ST's circuits: a strike on a data line flows through the upper diode into
  this capacitor. The CH340C moved 2.8 mm to the right to make room beside the pin.
- Seven more ground vias beside the ground pads (`GND_VIAS` in `run/build_pcb.py`) join the two pours.
- The green LED's datasheet link was dead; its spec now cites the one LCSC has today (20 mA, 2.5 to 3.0 V at 5 mA).
- A rebuild gave another routing each time: KiCad lists a board's parts by random ids, and the router's result depends
  on the order. `tools/board_export.py` now sorts them, so the same scripts and seed give the same board.

## What the first review changed (the first version was built with KiCad 9.0.2 and the old router.py)

- KiCad 10: the HRO USB-C footprint names its shell pads `SH` (KiCad 9: `S1`) - netlist and connector spec follow;
  `FOOTPRINT.GetField` instead of `GetFieldByName`; the project's footprint table uses `${KICAD10_FOOTPRINT_DIR}`.
- Routed with a whole-board router instead of `router.py` + a GND stitching script: it routes GND where the pours do not
  join it (`yield_nets: [GND]`).
- The 3V3 header pin's load is declared; the first version promised "about 480 mA left for your target" from the
  regulator's rating - the thermal limit is about 130 mA in total.
- VBUS bulk 10 µF -> 4.7 µF (11 µF -> 5.7 µF after the fuse).
- The USB-C body in the 3D view: KiCad does not ship the HRO model; the workbench's stand-in (`specs/models3d.yaml`,
  the GCT USB4105 body, legs within 0.03 mm) is set by `tools/models3d.py`.
- The CH340C's land pattern: JLC's SOP-16 pad rows sit 0.4 mm further out than KiCad's SOIC-16; `tools/cpl_check.py`
  now reports that as a `LANDPATTERN` warning (every JLC pad centre on its pad) - the first version needed a waiver.
- The CH340C's 100 nF caps: the placement rule now measures pad edge to pad edge (a cap could never get within 1.5 mm
  of a SOIC pin's centre).

## Earlier fixes (in the first version)

- Routing grid 0.025 mm: at 0.05 mm the 0.3 mm wide, 0.5 mm pitch USB-C pads walled CC1 / D+ / D- in.
- The USBLC6's GND pad is enclosed by the D+/D- tracks on top: a via between its pad columns (build_pcb) joins it to
  the bottom pour.
- JLC's SOT-23-5 / SOT-23-6 / SOP-16 footprints are rotated against KiCad's: `run/cpl_rotfix.yaml` (found by
  `tools/cpl_check.py`).
