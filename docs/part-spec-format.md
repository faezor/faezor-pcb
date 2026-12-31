# Part spec format (`specs/parts/*.yaml`, a board's `specs/*.yaml`)

One YAML file per part family, written from the part's **datasheet** - never from memory or from another board. It is
the **per-pin spec table** that the voltage-domain ERC (`tools/verc.py`), the power budget and the thermal budget read,
and it carries the part's **rules** for the board (`tools/speccheck.py`: boot straps, required pulls, decoupling,
programming interfaces, keep-outs). Every number and rule is traceable: `source` names the datasheet PDF by its sha256,
and each limit or rule cites a page and a short verbatim quote, which the checker finds in the PDF's text.

Where specs are looked up, the first one wins: the board's own `specs/parts/` and `specs/`, then the workbench's
`specs/parts/`. A board on faezor.ai keeps its specs in its own `specs/` (the site keeps only the board folder), and
its job image sets `PCBW_SPECS=board`: only the board's own specs count there.

**No part without its datasheet** (`bin/check`, step "datasheets + part rules"; each an ERROR that cannot be waived -
get the datasheet instead): every part that is not a generic passive needs a spec (`NO_SPEC`) whose `source` is a PDF
(`NO_DATASHEET`) that is there (`DATASHEET_MISSING`) and is the file the spec was written from (`DATASHEET_SHA`); a
cited quote that is not in the PDF's text makes the limit or rule it backs invalid (`QUOTE`). Generic passives need
none: resistors, capacitors, inductors and ferrite beads (chosen by value and package), plain pin headers and terminal
blocks, mechanical parts (mounting holes, fiducials, test points, net ties, solder jumpers, logos). Diodes and LEDs,
transistors, protection parts (TVS, ESD arrays, fuses, PTCs), crystals and oscillators, switches, connectors other than
plain headers, modules and ICs need theirs. A generic passive may still have a spec (a bead's DCR, an LED's Vf).

verc itself still models R, C, L, ferrite beads, LEDs and diodes from their reference prefix when they have no spec
(`NO_SPEC` stays a warning there; the gate above is speccheck's).

Illustrative excerpt (the real file is `specs/parts/TCAN1044V.yaml`):

```yaml
mpn: TCAN1044VDRQ1                  # canonical MPN
match: [TCAN1044VDRQ1, TCAN1044V]   # matched against component mpn, value, lib_id symbol name
source:                             # the datasheet: the PDF in the board, or (workbench specs) url + sha256 only
  file: research/tcan1044v.pdf
  sha256: 0b1c...                   # sha256sum of the PDF
  url: "https://www.ti.com/lit/ds/symlink/tcan1044v.pdf"
  title: "TI SLLSF15C (2023)"
cite:                               # the tables the numbers come from: PDF page + a short quote of its text
  pins: {page: 3, quote: "Pin Functions"}
  abs_max: {page: 5, quote: "Supply voltage VCC -0.3 6 V"}
  roc: {page: 6, quote: "VCC Supply voltage 4.5 5.5 V"}
kind: ic                            # ic | ldo | buck | oscillator | crystal | connector | bead | led | diode
package: SOIC-8
theta_ja: 105.9                     # degC/W, JEDEC 2s2p unless noted (thermal budget)
tj_max: 150                         # degC, max operating junction temperature
pins:
  "1": {name: TXD,  type: input,  ref: VIO, max: VIO+0.3, abs_max: 6.0}
  "2": {name: GND,  type: ground}
  "3": {name: VCC,  type: supply, min: 4.5, max: 5.5, abs_max: 6.0, i_max: 70}   # i_max in mA
  "4": {name: RXD,  type: output, ref: VIO}
  "5": {name: VIO,  type: supply, min: 1.7, max: 5.5, abs_max: 6.0, i_max: 0.5}
  "6": {name: CANL, type: bus}
  "7": {name: CANH, type: bus}
  "8": {name: STB,  type: input,  ref: VIO, max: VIO+0.3, abs_max: 6.0}
```

## Pin fields

| field     | meaning |
|-----------|---------|
| `name`    | datasheet pin name. Cross-checked against the KiCad symbol's pin name when the symbol library is found (mismatch = wrong spec or wrong symbol). |
| `type`    | `supply`, `ground`, `input`, `output`, `io`, `analog` (treated like input), `supply_out` (regulator output), `bus` (external bus pin, not checked), `nc`, `passive` (not checked). |
| `min`/`max` | operating range. For `supply`: the net's whole voltage range must lie inside. For inputs: the net's max voltage must be `<= max` (`INPUT_MAX`) and `<= abs_max` (`ABS_MAX`); both are errors — being outside the recommended operating conditions is out of spec. Marginal, understood cases get a waiver with a reason in the board's `erc.yaml`. |
| `abs_max` | absolute maximum rating. Exceeding it is always an error. |
| `ref`     | name of the pin of the same part whose net voltage the expressions refer to (e.g. `VDD`). An `output` drives its net to `[0, V(ref)]`. |
| expressions | `max`/`abs_max`/`min` can be numbers or `PIN+x` / `PIN-x` / `k*PIN`, evaluated against the worst case (the ref pin's **lowest** voltage for maxima). |
| `ft`      | STM32-style 5 V tolerant flag. Informational; put the actual limit in `abs_max`. |
| `i_max`   | worst-case current drawn through this supply pin, mA (power budget). `i_typ` optional. |
| `nc_ok`   | pin may be left unconnected without a warning (default true for `nc`). |
| `cap`     | `[min, max]` µF from this net to GND (regulator / reference bypass). Nominal values, no DC-bias derating. |
| `notes`   | part-level dict/list of caveats; mark anything not read from a datasheet table as `unverified`. |
| `note`    | free text: datasheet table, required external parts, anything a reviewer should know. |
| `requires`| `connected` → warn if unconnected (e.g. EN pins that must not float). |

## Part-level fields by `kind`

* `ldo`: `vout` (V, or omitted if set per board), `vout_tol` (fraction, default 0.02),
  `iout_max` (mA), `iq` (mA), `dropout` (V at iout_max), `in` / `out` (pin names),
  `tsd` (thermal-shutdown min, degC).
* `buck`: `vref` (FB voltage), `fb`, `in`, `out_net` resolved from the FB divider
  (the divider is read from the netlist resistors and checked), `iout_max`,
  `efficiency` (fraction at the operating point, used for input current and loss),
  `vin_min`/`vin_max`, `sw` (switch pin, used by the power-loop review).
* `oscillator`: `vdd` pin; its `out` pin drives `[0, V(vdd)]`.
* `bead`: `dcr` (ohm), `i_rated` (mA).
* `led` / `diode`: `vf_min` (V) — used to propagate the worst-case (highest)
  voltage through the part.
* `connector`: pins may carry `type: supply_in` with `min`/`max` to declare an
  external rail (`J1.1 +5V 4.75..5.25`). Board files can do the same.

Kinds of the simulation tier (the static checks in verc, the ngspice stages of faezor.ai's hardware checks); every
value from the datasheet, with the usual `source`:

* `pwm_controller` (a switching-converter controller): `control_pin: {pin: CTL, sense: "higher = more duty" |
  "lower = more duty", pullup: VB, v_stop: 1.5}` - the pin the feedback optocoupler drives, which way more duty is,
  where its pull-up comes from (`internal` when the IC has one), and the stop-switching threshold (TPS23753A: VZDC);
  `gate` (pin name), `fsw_hz`, `dmax`, `cs_gain` (control-to-current-sense), `vcs_max` (V), `slope_mv`,
  `soft_start_us`, `uvlo: {on, off}` (V), `ivc_ma`, `i_start_ma`, `blank_ns`. The table per controller family is the
  flyback stage's main input.
* `opto` (an optocoupler): `ctr: [min, max]` (current transfer ratio of the part's bin, as a factor), `led: [A, K]`
  and `transistor: [C, E]` (pin numbers), optional `pole_hz`.
* `shunt_ref` (TL431 and alike): `vref` (V), `ika_min` (mA, the datasheet's maximum of the minimum cathode current),
  `k` (cathode pin name, default K).
* `tvs`: `vrwm` (working voltage), `vbr: [min, max]` (breakdown), `vc` (clamping voltage at `ipp`), `ipp` (A).
* `dac`: `vref` (V, the internal reference), `gain` (the largest output gain), `vdd` (pin name), `vout_clip`
  (expression, default `VDD-0.01`: where the output stops), outputs as `type: output` pins.
* `opamp`: `inp`, `inn`, `out`, `vcc` (pin names), `voh_drop` (V below VCC the output stops), `vol`, `gbw_hz`,
  `slew_v_us`, `iout_ma`, `vcm: [min, max]` (V, or expressions).
* `fet` (a switch transistor): `bvdss` (V), `rds_on` (ohm), `coss_pf`, `tr_ns`, `qg_nc`.
* `transformer`: `lp_uh` (primary inductance), `lleak_uh` (leakage, max), `windings: {pri: [1, 2], sec: [5, 6],
  aux: [3, 4]}` (pin numbers), `ratio: {sec: 0.5, aux: 0.5}` (turns per primary turn).
* `ptc` (a resettable fuse): `r_min`, `r1_max` (ohm), `i_hold` (A).

## Board file (`boards/<b>/erc.yaml`)

```yaml
ambient_max: 70          # degC, thermal budget
rails:                   # externally supplied nets
  +5V: {min: 4.75, max: 5.25}
overrides:               # per-ref values that depend on the board, e.g. LED current
  LED1: {i: 3.2}
  R35: {p_rated: 0.5}    # a resistor's power rating in W, when neither its value / MPN nor its package says it
  R12: {p_w: 0.3, why: "gate driver bleeder, simulated"}   # a dissipation verc cannot work out (W)
switch_nodes:            # switching converters' switch nodes: what an RC snubber on them dissipates (C·ΔV²·f)
  SW_FLY: {f_khz: 250, swing_v: 110, why: "TPS23753 flyback drain: 57 V in + 12 V x Np/Ns reflected + ring"}
requirements:            # what a line must do, machine-readable (the README is not): by net name or connector pin
  AN1: {max: 10.0, min: 0.0, why: "0..10 V analog output for the PLC input"}
  "J3.2": {i_max: 0.6, why: "PoE class 3: 12 V x 0.6 A to the load"}
connector_loads:         # mA drawn OUT of the board through connector pins (a target powered from a header)
  J2.3: {i: 80, why: "3V3 pin: the target's supply"}   # or just  J2.3: 80

waive:                   # accepted findings, each with a reason
  - {id: "NO_SPEC:J3", why: "UART header, external"}
functional_safety: asil_d   # optional: the parts must suit ISO 26262 ASIL D (tools/safetycheck.py, "Functional safety")
safety_roles: {U3: safety}  # optional: a part's safety role on this board (overrides its spec's safety.role)
```

`connector_loads` counts like any other load: rail budget, regulator rating, thermal budget. A regulator output that
reaches a connector pin with no declared load is a warning (`CONN_LOAD_UNDECLARED`) that says what the regulator can
supply in total - the lower of its `iout_max` and its thermal limit (`theta_ja`, `tj_max`/`tsd`, `ambient_max`, the
highest input voltage) - and how much of it the board itself uses; the report's "Power out through connectors" table
shows the same per pin. Declare what the connected device may draw (0 if nothing draws from the pin) and quote the
"left" number, not the regulator's datasheet rating, as the current available to the user.

### The static simulation tier

Four checks that read the circuit, not the layout, and need the spec kinds above (`docs/HWSIM-ROUTINE.md` in the
faezor repo has the routine they come from; each of them caught a bug on a real board that the gate and both EMC
loops passed):

* `RAIL_ABS_MAX`: a rail's worst-case voltage against the lowest absolute maximum of the supply pins on it - over it
  an error, within 15 % a warning (no room for a hot-plug or surge transient: the hot-plug stage's rails,
  `Board.surge_rails()`); `TVS_CLAMP`: a TVS on the rail that clamps (`vc`) above that minimum; `TVS_VRWM`: one whose
  working voltage is below the rail's maximum.
* `OPTO_POLARITY` / `CTL_NO_START` / `CTL_NO_PULLUP`: the optocoupler on a PWM controller's control pin must pull it
  toward less duty when the TL431 conducts (`control_pin.sense`); wired the other way the loop runs away, and with
  no LED current the pin sits at ground, below `v_stop` - the converter never starts. The report's "PWM feedback"
  table shows what was found.
* `DAC_CLIP` / `REQ_RANGE`: a DAC's full scale (`vref` x `gain`) against its output swing at VDD, then the chain after
  it (an op-amp with its feedback resistors, a series diode) against `requirements` for the line - a line that cannot
  reach its required maximum is an error that names every factor ("DAC clipped at 3.19 V x gain 2.5 = 7.98 V").
* `TL431_BIAS`: a shunt reference fed only through the opto LED (no bias resistor across it, none to a rail): at its
  minimum cathode current the opto already conducts CTR_max x IKA_min, which through the control pin's pull-up may
  hold the pin below `v_stop` - the converter stops at light load.

### Resistor dissipation

verc works out what a resistor dissipates where it can, and compares it with the resistor's rating - `p_rated` in
`overrides` or its spec, a power in its value or MPN (`1/4W`, `0.5W`, `250mW`), else the usual thick-film rating of
its package (0402 63 mW, 0603 100 mW, 0805 125 mW, 1206 250 mW, 1210 500 mW, 2010 750 mW, 2512 1 W):

* across two rails (a bleeder, a dummy load, a divider between supplies): the worst-case voltage across it, V²/R
  (two nets of one rail tree - a current shunt - are left out);
* an RC snubber on a switch node: R in series with a cap through a net only those two touch, hanging off a node in
  `switch_nodes` - the cap is charged and discharged through R every cycle, P = C·ΔV²·f. An RC on a net that looks
  like a switch node (a winding - inductor or transformer `T*` - and a transistor `Q*` or a `SW`/`LX`/`PH`/`DRAIN`
  pin) with no declaration is a warning (`SNUBBER_UNDECLARED`): declare the node with its switching frequency and its
  peak-to-peak swing (a flyback: input voltage plus reflected voltage, plus the leakage ring the snubber exists for);
* `p_w` in `overrides`: a dissipation worked out elsewhere (a simulation).

Over the rating is an error (`RES_POWER`), over 60 % of it a warning (the usual derating); a dissipation over 50 mW
with no known rating is a warning (`RES_RATING`). The report's "Resistor dissipation" table lists each one. A flyback's
snubber resistor dissipated 0.46-0.56 W on a 1/4 W part and nothing caught it before this check.

## The datasheet: `source`, `docs`

```yaml
source:
  file: research/xyz123_datasheet.pdf   # path in the board (faezor.ai boards: always - the site keeps the board)
  sha256: 3f5a...                       # of that file: the spec was written from exactly this PDF
  url: "https://vendor.example/xyz123.pdf"   # where it came from (lets tools/fetch_datasheet.py --fill restore it)
  title: "XYZ123 datasheet rev 2.1"     # optional, for people
docs:                                   # more documents the spec cites (a hardware design guide, a reference manual)
  hdg: {file: research/xyz123_hdg.pdf, sha256: 9c1e..., url: "https://vendor.example/xyz123_hdg.pdf"}
```

- **PDFs never go into git** (the vendors' copyright). `boards/*/research/**/*.pdf` and `examples/*/research/**/*.pdf`
  are git-ignored; `python3 tools/fetch_datasheet.py --fill boards/<b>` puts every PDF the board's specs cite back -
  from a file on this machine with that sha256 (the caches `datasheets/`, `cache/`; `PCB_WB_PDF_SEARCH` adds folders),
  else downloaded from `url` - and checks the sha256 (a vendor that changed its PDF is a `FILL_FAIL`: read the new one
  and update the spec).
- **The workbench's own specs** (`specs/parts/`, shared by many boards) give `url` + `sha256` without `file`: the PDF is
  `datasheets/sha256/<sha256>.pdf`, the git-ignored cache (`PCB_WB_DATASHEETS` moves it). `--fill <board>` fills it;
  `--add <file.pdf>` puts in a PDF downloaded by hand (a vendor login - the user downloads, we read).
- `tools/fetch_datasheet.py <C-number|MPN> --board boards/<b>` downloads LCSC's copy into the board's `research/` and
  prints the `source:` line.
- A datasheet a user uploads may be under NDA: specs made from it stay in that board and are never copied into anything
  shared (`specs/parts/`, an example, a share page, a report). `run/out/speccheck_report.md` never quotes a datasheet.

## Citations: `cite`, `unverified`

- `cite: {page: N, quote: "..."}` (or a list of them; `doc: hdg` for another document) on a pin, a rule, or the spec
  (a map of named ones: `cite: {pins: ..., abs_max: ..., roc: ...}` for the tables the spec's numbers come from).
- `page` is the PDF's page (1 = the first page of the file, as `pdftotext -f` counts), not the number printed on it.
- `quote` is copied from `pdftotext -layout -f N -l N <pdf> -` (or the PDF): a table row or a sentence, 8 characters
  or more. It counts as found when it is in the page's text after both are normalised (Unicode NFKC, dashes and quotes
  unified, micro and ohm signs spelled out, words broken over a line end joined, whitespace collapsed, case folded) in
  either of pdftotext's two readings of the page; failing that, comparing letters, digits and `. , % + < > = / :` only
  (a table's column gaps, a hyphenated break). The text is cached by sha256 (`datasheets/text/`).
- Found on another page than cited: `QUOTE_PAGE` (a warning). Not found: `QUOTE` (an error) - the rule it backs is not
  checked until the quote is fixed. A PDF without a text layer (a scan) cannot back any quote.
- A value that is not in the datasheet (a guess, a typical value used as a limit) is marked: `unverified: true` on a pin
  or rule, or a note whose text says `unverified` - `UNVERIFIED` warnings; an unverified rule reports what it finds as
  warnings. A spec with limits and no citation at all: `UNCITED` (a warning).

## Rules (`rules:`)

What this board must do for the part, read from its datasheet. The checker knows no chip families, only these generic
types. Every rule cites the page it comes from (or is `unverified`); `why:` (plain words) goes into the messages.
Pins are named by their spec name (`BOOT0`) or number. Findings are `CODE:REF.PIN` (`STRAP:U1.GPIO0`), or
`KEEPOUT:REF.<id>`; waive one in `erc.yaml` with a reason: `waive: [{id: "STRAP:U1.GPIO0", why: "..."}]` (or
`CODE:REF` for all its pins).

```yaml
rules:
  - type: strap               # the level a pin needs at reset
    pin: GPIO0
    level: high               # high | low | defined (either, but not floating)
    internal: pull-up         # the chip's own pull at reset (from the datasheet): pull-up | pull-down | none (default)
    allow: [Q2]               # parts allowed to drive the net at reset (an auto-download circuit the datasheet shows)
    max_cap: 10n              # optional: no capacitor above this on the net (or behind one series R / diode)
    why: "boot from flash"
    cite: {page: 22, quote: "GPIO0 ... SPI Boot"}
  - type: pull                # a pull-up / pull-down the datasheet requires
    pin: EN
    to: up                    # up | down
    min: 10k                  # ohms, optional (the parallel value of every pull on the net)
    max: 100k
    rail: VDD                 # optional: the pull-up must go to the net of this pin
    cite: {page: 30, quote: "..."}
  - type: decoupling          # capacitors to GND per supply pin group
    pins: [VDD3P3, VDD3P3_CPU]
    caps: [{value: 100n, count: 2}, {value: 10u, count: 1}]   # value +-20 % (tol: 0.1), or {min: 1u, count: 1}
    within: 3                 # mm from a pin of the group (pad centre to pad centre) in the layout; optional
    cite: {page: 31, quote: "..."}
  - type: reach               # a netlist path from pins to a connector (a programming or debug interface)
    pins: [U0TXD, U0RXD]
    to: connector             # connector (J*, P*, CN*, connector footprints, test points) | [J2, U5] (ref patterns)
    same: true                # optional: all pins reach one part together
    cite: {page: 30, quote: "..."}
  - type: keepout             # no copper in an area around the footprint
    id: antenna
    area: [-9, -12.8, 9, -6.5]   # x0, y0, x1, y1 in mm, the footprint's own frame (as in its library: top side,
                                 # unrotated, KiCad's y down)
    layers: all               # all | [F.Cu, B.Cu, In1.Cu, ...]
    edge: true                # optional: the area lies at the board edge (touches or crosses the outline, +-0.5 mm);
                              # edge: outside - part of it must reach past the outline
    cite: {page: 34, quote: "..."}
```

What each one checks:

- **strap**: the pin's net is tied to a rail or GND, or pulled (resistors to a supply rail or GND) to the required level
  - or, without a pull, the chip's own `internal` pull decides; floating is an error. Then whatever else on the net
  could drive it during reset: an `output` pin of another part's spec (error), an `io` / `bus` pin (warning, unless its
  spec says `reset: hi-z`), a part without a spec of that pin, a connector pin, anything through one series resistor or
  diode (warnings). Push buttons drive only while pressed and are not counted. With `max_cap`, a capacitor to GND or a
  rail on the net, or behind one series resistor or diode, above that value is an error: it holds the pin while it
  charges.
- **pull**: a resistor from the net to a supply rail (`up`; to `rail`'s net when given) or GND (`down`); the parallel
  value inside min..max. A pull the other way too is a warning.
- **decoupling**: capacitors with one side on the group's net(s) and the other on GND: each `caps` entry needs `count`
  of them at `value` +-tol (or >= min); with a board file, each must be within `within` mm of a pin of the group (the
  closest ones are taken). Without a board file yet, only the netlist part is checked.
- **reach**: from each pin through series resistors, inductors, ferrite beads and jumpers (not capacitors, not through
  power or ground nets) to a pin of a target part.
- **keepout**: tracks, arcs, vias, other parts' pads and zone fills on the given layers inside the area (the part's own
  pads do not count); with `edge`, the area must reach the board outline.

## Functional safety: `safety:` (ASIL D parts)

When the board's erc.yaml has `functional_safety: asil_d` (faezor.ai writes that line from a board's "ASIL D parts"
setting and keeps it in step before and after every run; in the repo, write it yourself), `bin/check` runs the step
"functional safety (ASIL D parts)" (`tools/safetycheck.py`). It knows no chip families either: each part's spec says
what the part's own documents state about ISO 26262 and AEC-Q, as quotes checked against the PDF like every other quote
(a quote that is not there is a `QUOTE` error in the datasheets step, and the claim it backs counts as missing).

```yaml
safety:
  role: mcu                 # mcu (the microcontroller) | safety (an IC that carries a safety function on this board:
                            # the supply and its voltage monitoring / watchdog, a gate driver, current sensing in the
                            # safety path, a communication transceiver) | other (default)
  function: "3.3 V / 5 V supply, voltage monitor, window watchdog, fail-safe output"   # plain words, role safety
  asil:                     # the vendor's statement that the part suits ASIL D, or its role in an ASIL D system
    cite: {page: 1, quote: "Developed according to ISO 26262 for ASIL D applications"}
  aec_q:                    # its AEC-Q qualification (AEC-Q100 ICs, AEC-Q101 discrete semiconductors, AEC-Q200
    cite: {page: 1, quote: "Qualified according to AEC-Q100 Grade 1"}   # passives and crystals)
  diagnostics:              # the MCU: lockstep cores or the equivalent diagnostics its vendor documents
    cite: {page: 1, quote: "dual-core lockstep"}
  missing: ["safety manual (vendor NDA)", "FMEDA report"]   # documents asked for and not available
```

- The ASIL quote must say ASIL D (`ASIL D`, `ASIL-D`, `ASIL B(D)` - a part for its role in an ASIL D system -, "up to
  ASIL D"); the AEC-Q quote must name the AEC-Q document that fits the part (Q100 / Q103 / Q104 for an IC, Q101 / Q102
  for a discrete semiconductor, Q200 or Q100 for a crystal or an oscillator). A safety manual or FMEDA report the spec
  cites goes under `docs:` (`cite: {doc: sm, page: 4, quote: "..."}`); one under NDA stays in the board.
- Findings (waivable in erc.yaml with a reason, like the rules): `SAFETY_ASIL:<ref>` (the MCU or a part with role
  safety without a quoted ASIL D claim), `SAFETY_AECQ:<ref>` (an IC or a discrete semiconductor without a quoted AEC-Q
  qualification; a crystal or an oscillator: a warning), `SAFETY_NO_MCU:board` (no part has role mcu), `SAFETY_ROLE:<ref>`
  (an unknown role), `SAFETY_DIAG:<ref>` (a warning: the MCU's lockstep / diagnostics not quoted). `SAFETY_MODE:board` (an
  unknown `functional_safety` value) cannot be waived: a typo must not switch the check off. `safety.missing` is listed
  as `SAFETY_DOCS:<ref>` (info).
- Not checked: whether every IC with a safety function has role safety (the designer's call, written in README.md), the
  generic passives' AEC-Q200 grade (they have no spec), connectors, the safety architecture. Nothing here certifies a
  board: hazard analysis, FMEDA, safety software and the ISO 26262 process are the system designer's work.
- `python3 tools/safetycheck.py --spec <spec.yaml> <board>` checks one spec's safety block while it is written;
  `run/out/safety_report.md` lists each part's role, the page of its ASIL D claim and its AEC-Q document - never quotes.
