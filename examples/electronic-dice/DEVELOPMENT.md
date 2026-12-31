# How this board came about

Task: "an led cube, pressing a small button chooses a number at random between 1-6, usb c". Defaults in README.md.

- MCU: STM32G030F6P6 (SWD, easy tooling) over a CH32V003 or PY32, which JLC hardly had in stock.
- Only four GPIOs: dice faces are symmetric (centre / two diagonals / sides).
- No fuse or ESD diode: the USB data lines are unused (left open), the board draws < 40 mA.
- Reused from the usb-uart example: USB-C receptacle, RT9013-33 LDO, CC resistors, 0603 passives, routing settings.
- Placement fixes before routing: courtyard overlaps (button vs. header, LDO caps), input cap rule (a 1 uF cap anchored
  to the LDO input is needed besides the 4.7 uF at the connector).
- Gate: JLC CPL check wanted +270 deg for the TSSOP-20 (`run/cpl_rotfix.yaml`); the TS-1187A button's pad numbers
  differ from JLC's footprint (positions identical) - waived in `erc.yaml`.

## The review of 2026-12-30

- Two capacitors ST's datasheet asks for were missing: 100 nF at NRST (C4, Figure 19) and 4.7 uF at the supply pin
  (C6, Figure 9). Both are now rules in `specs/STM32G030F6P6.yaml`, so the gate checks them.
- The microcontroller is ordered on tape (C529330, 16,800 in JLC's stock) instead of C724040 (154 left); same chip.
- Every spec names its datasheet (link and checksum) and cites the pages its limits come from.
- Header labels 0.8 mm high instead of 0.7 (JLC's minimum); the text on the back no longer crosses a via.
- Eight ground vias (`GND_VIAS` in `run/build_pcb.py`) join the two ground pours beside the chips.
- Routed again with the current pcbr: 211 mm, 17 vias (8 of them the ground vias), every track at 0 / 45 / 90 degrees.
  Picked from 36 runs (12 seeds, via cost 3 / 5 / 10; 34 were clean): fewest vias, little copper cut out of the bottom
  ground.
