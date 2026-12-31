# Schematics (`tools/schgen.py`)

A board's schematic is generated from its netlist - `gen/build.py` calls
`schgen.write(project/board.kicad_sch, graph, parts, lib, title=...)` after writing `run/state/circuit_graph.json` and
the symbols (`tools/symgen.py`). Nothing is drawn by hand; the generator draws it the way an engineer would, and
`tools/schcheck.py` checks the result.

## What it looks like

- **A4 landscape only.** One sheet when the design fits. Otherwise KiCad hierarchical sheets, split by function:
  2-4 sheets - the first sheet is the root and carries a small "Sheets" index (one sheet symbol per other sheet);
  5 or more - an overview page first (one sheet symbol per sheet with the blocks on it, and the power tree: where power
  enters, through which fuse / bead / regulator to which rail), then one sheet per function. With more sheets than
  fit as cards the overview lists them as an index: a slim symbol per sheet, down the columns. Every sheet has a filled
  title block: board title, sheet name (comment 1), date, revision, "faezor PCB", page n/m (KiCad's `Id`).
- **One framed block per function**, its heading and notes on top: the groups of `run/annotations.yaml` (below), else
  one block per IC unit / connector with its support parts, named from the parts ("+3V3 supply: RT9013-33GB (U2)").
  Small ICs (ESD arrays, crystals, transistors, <= 8 pins) join the block of the IC or connector they serve.
- **Flow:** power input connectors and regulators first (left / top), then the main IC, peripherals, output connectors,
  LEDs / buttons / test points, mounting holes. Sheets keep functions together: power, main IC, peripherals,
  connectors, the rest.
- **Symbols** (`symgen.py`): supply pins on top of an IC, ground pins at the bottom (regulators keep VIN left and VOUT
  right; connectors keep their pin order; a unit with more than 8 supply names keeps them on its sides); R, C, L,
  ferrite, fuse, LED, diode, crystal, button, jumper, MOSFET, test point and mounting hole get their usual graphic; a
  unit taller than 50 pin rows is split into units ("PORT (1/2)").
- **Power:** supply symbols point up, ground points down; an IC's same-rail top pins share one bar and one symbol.
  Every rail nothing drives (a connector's VBUS, GND, a filtered rail) gets a PWR_FLAG next to where it enters.
- **Support parts sit at the pin they serve:** decoupling caps in a row on their rail above the IC (input caps wired
  to a regulator's VIN, output caps to its VOUT); pull-ups, pull-downs, series parts, LED chains, crystals beside their
  pin, wired to it when the net is theirs alone. `graph["anchors"]` (`{"C5": "U1.16"}`) says which pin a cap or
  resistor serves; without it the nearest IC pin through signal nets, or for a cap between rails the IC with the most
  pins on that rail (bulk caps: the regulator, or the power connector a rail enters through). Too many to stack beside
  the pins: they become a block of their own next to it ("LEDs", "...: support parts"), connected by labels.
- **Labels:** every net is named (a label where wires do not show it). Local labels within a sheet, global labels for
  nets on more than one sheet; rails are power symbols everywhere. Wires are short and orthogonal, never through a
  symbol, text or frame; a junction dot at every T; all connection points on KiCad's 1.27 mm grid; nothing overlaps.

## Notes: `run/annotations.yaml`

The same file feeds the 3D view's part markers (`tools/parts3d.py`) and the schematic's blocks (schema:
`tools/annotations.py`), so the names match:

```yaml
- refs: [U2, C2, C3]                   # the parts of the group
  name: 3.3 V regulator                # the block's heading (and the 3D marker's name)
  what: Makes the 3.3 V supply from the USB 5 V.          # first line of the block's note
  notes:                               # optional design notes, one per line in the block
    - RT9013-33 in SOT-23-5 - its heat is the limit - about 130 mA in total at 5.5 V in and 50 degC.
- note: Header J2 is 3.3 V logic.      # a note of its own: in the block holding refs / the group named by block,
  refs: [J2]                           # or (neither) in a "Notes" block
```

Notes are what an engineer writes on a schematic: why a value, limits (current, voltage, thermal), a header's pinout
and logic level, boot / reset behaviour, DNP or option parts, test points - a handful per board, each true to the
design (`examples/usb-uart/run/annotations.yaml` is the reference). Without the file, regulators get a note from their
spec (in, out, current). Write it when the netlist is final and run `gen/build.py` again; `tools/release.sh`
regenerates the schematic when the file is newer than it.

## Checks

`tools/schcheck.py boards/<b>` (no KiCad needed) reads the written files and reports `sheet_size` (A4 landscape),
`connectivity` (the drawn nets equal the graph pin by pin, names included), `overlaps`, `wire_through` (a wire across a
symbol, text, label or frame, or a pin on a wire's middle), `off_grid`, `page` (inside the frame, clear of the title
block) and `dangling` -> `SCHCHECK_OK` / `SCHCHECK_FAIL`. `schgen.write()` runs it on every schematic it writes:
a connectivity difference raises, anything else prints `SCHGEN_WARN`. `tools/netaudit.py` strips KiCad's sheet path
from local-label net names (`/Power/VBUS` -> `VBUS`).

KiCad's ERC on the generated schematic: no `power_pin_not_driven` (PWR_FLAGs); a rail that also has a bidirectional
pin on it (a MOSFET gate typed bidirectional, a GPIO that powers a sensor) gives a `pin_to_pin` warning with its flag.

## API

`write(path, graph, parts, lib, project="board", title="", rev=None, date=None, annotations=None, notes=None)` ->
`{"units", "labels", "no_connects", "page_mm": (297, 210), "pages", "sheets": [{file, name, page}], "blocks"}`.
`rev` defaults to `graph["rev"]` or "1", `date` to `SOURCE_DATE_EPOCH` or today; `annotations` (a list) replaces
`run/annotations.yaml`; `notes` adds general notes. UUIDs are derived from the content, so an unchanged netlist gives
an unchanged file. Sub-sheets are `board-<sheet name>.kicad_sch` next to the root; ones from an earlier run that are
no longer used are removed. Old build scripts keep working: `schgen.PAGE_W` / `GAP` are accepted and ignored;
`symgen.library()` now also writes the power symbols (`PWR_SUPPLY`, `PWR_GND`, `PWR_GND_SIDE`, `PWR_FLAG`), and
`schgen` adds them to a board library written without them.
