# Voltage-domain ERC — usb-uart

0 error(s), 0 warning(s). Ambient 50 °C. Specs: `specs/parts/`.

## Findings

| sev | code | where | detail |
|---|---|---|---|
| INFO | RAIL_ABS_MAX | U3.5 | VBUS at 5.50 V has under 15% headroom to the 6 V absolute maximum of U3.5: a hot-plug or surge transient can exceed it - simulate the input (hot-plug stage) or clamp lower  [waived: U3 is the surge clamp itself: the 6 V is its lowest breakdown voltage (datasheet Table 2), the point where it starts to clamp, not a limit it must stay under] |

## Rails (power budget)

| rail | source | V | load mA | rated mA | use | nets |
|---|---|---|---|---|---|---|
| +3V3 | U2 | 3.23..3.37 | 92.0 | 500 | 18 % | +3V3 |
| VBUS | external | 4.75..5.5 | 442.1 | - |  | VBUS, +5V |

### Loads

| rail | net | ref.pin | mA |
|---|---|---|---|
| +3V3 | +3V3 | U1.16 | 12.00 |
| +3V3 | +3V3 | J2.3 | 80.00 |
| VBUS | +5V | J2.2 | 350.00 |
| VBUS | +5V | U2.in | 92.05 |

### Beads / series inductors

| ref | from | to | mA | DCR Ω | drop mV | rated mA |
|---|---|---|---|---|---|---|
| F1 | VBUS | +5V | 442.1 | 0.5 | 221.0 | 750 |

## Thermal budget

| ref | part | P mW | basis | θJA °C/W | Tj °C | limit °C | |
|---|---|---|---|---|---|---|---|
| U1 | CH340C | 40 | Σ V·I_max of supply pins | 100 | 54 | 125 | ok |
| U2 | RT9013-33GB | 209 | (5.50-3.23) V x 92 mA | 250 | 102 | 125 | ok |
| U3 | USBLC6-2SC6 | 0 | Σ V·I_max of supply pins | 300 | 50 | 125 | ok |

## Rails against absolute maxima

| rail | max V | lowest abs max | pin | TVS | |
|---|---|---|---|---|---|
| VBUS | 5.50 | 6 | U3.5 | - | WAIVED |
| +3V3 | 3.37 | 6 | U1.16 | - | ok |

## Power out through connectors

Regulator outputs that leave the board (declared in erc.yaml `connector_loads`; the regulator's total capacity is the lower of its rating and its thermal limit at the worst-case input and ambient).

| pin | rail | source | declared mA | rated mA | thermal mA | board's own mA | left mA | |
|---|---|---|---|---|---|---|---|---|
| J2.3 (3V3) | +3V3 | U2 | 80 | 500 | 132 | 12 | 120 | 3V3 pin: the RT9013 (SOT-23-5, 250 degC/W) sheds 0.3 W at 50 degC ambient, ~130 mA in total at 5.5 V in, the board uses ~15 mA; 80 mA keeps its junction near 100 degC |

## Per-pin table

| ref | pin | name | type | net | V | limit | status |
|---|---|---|---|---|---|---|---|
| D1 | 1 | K | passive | GND | 0 |  | ok |
| D1 | 2 | A | passive | LED_PWR | 4.53..5.5 |  | ok |
| D2 | 1 | K | passive | TXD | 0..3.37 |  | ok |
| D2 | 2 | A | passive | LED_TX | 3.23..3.37 |  | ok |
| D3 | 1 | K | passive | RXD | 0..3.37 |  | ok |
| D3 | 2 | A | passive | LED_RX | 3.23..3.37 |  | ok |
| F1 | 1 | 1 | passive | VBUS | 4.75..5.5 |  | ok |
| F1 | 2 | 2 | passive | +5V | 4.53..5.5 |  | ok |
| J1 | A1 | GND | passive | GND | 0 |  | ok |
| J1 | A4 | VBUS | passive | VBUS | 4.75..5.5 |  | ok |
| J1 | A5 | CC1 | passive | CC1 | 0 |  | ok |
| J1 | A6 | DP1 | passive | USB_DP | ? |  | ok |
| J1 | A7 | DN1 | passive | USB_DN | ? |  | ok |
| J1 | A8 | SBU1 | passive | - | ? |  | nc |
| J1 | A9 | VBUS | passive | VBUS | 4.75..5.5 |  | ok |
| J1 | A12 | GND | passive | GND | 0 |  | ok |
| J1 | B1 | GND | passive | GND | 0 |  | ok |
| J1 | B4 | VBUS | passive | VBUS | 4.75..5.5 |  | ok |
| J1 | B5 | CC2 | passive | CC2 | 0 |  | ok |
| J1 | B6 | DP2 | passive | USB_DP | ? |  | ok |
| J1 | B7 | DN2 | passive | USB_DN | ? |  | ok |
| J1 | B8 | SBU2 | passive | - | ? |  | nc |
| J1 | B9 | VBUS | passive | VBUS | 4.75..5.5 |  | ok |
| J1 | B12 | GND | passive | GND | 0 |  | ok |
| J1 | SH | SHIELD | passive | GND | 0 |  | ok |
| J2 | 1 | GND | passive | GND | 0 |  | ok |
| J2 | 2 | 5V | passive | +5V | 4.53..5.5 |  | ok |
| J2 | 3 | 3V3 | passive | +3V3 | 3.23..3.37 |  | ok |
| J2 | 4 | TXD | passive | TXD | 0..3.37 |  | ok |
| J2 | 5 | RXD | passive | RXD | 0..3.37 |  | ok |
| J2 | 6 | DTR | passive | DTR | 0..3.37 |  | ok |
| J2 | 7 | RTS | passive | RTS | 0..3.37 |  | ok |
| J2 | 8 | CTS | passive | CTS | 0..3.37 |  | ok |
| U1 | 1 | GND | ground | GND | 0 |  | ok |
| U1 | 2 | TXD | output | TXD | 0..3.37 |  | ok |
| U1 | 3 | RXD | input | RXD | 0..3.37 | max 3.23 abs 3.73 | ok |
| U1 | 4 | V3 | supply | +3V3 | 3.23..3.37 | min 3.1 max 3.6 abs 6 | ok |
| U1 | 5 | UD+ | bus | USB_DP | ? |  | ok |
| U1 | 6 | UD- | bus | USB_DN | ? |  | ok |
| U1 | 7 | NC | nc | - | ? |  | nc |
| U1 | 8 | OUT# | output | - | ? |  | nc |
| U1 | 9 | CTS# | input | CTS | 0..3.37 | max 3.23 abs 3.73 | ok |
| U1 | 10 | DSR# | input | - | ? |  | nc |
| U1 | 11 | RI# | input | - | ? |  | nc |
| U1 | 12 | DCD# | input | - | ? |  | nc |
| U1 | 13 | DTR# | output | DTR | 0..3.37 |  | ok |
| U1 | 14 | RTS# | output | RTS | 0..3.37 |  | ok |
| U1 | 15 | R232 | input | - | ? |  | nc |
| U1 | 16 | VCC | supply | +3V3 | 3.23..3.37 | min 3.1 max 3.6 abs 6 | ok |
| U2 | 1 | VIN | supply | +5V | 4.53..5.5 | min 2.2 max 5.5 abs 6 | ok |
| U2 | 2 | GND | ground | GND | 0 |  | ok |
| U2 | 3 | EN | input | +5V | 4.53..5.5 | min 0 max 5.5 abs 6 | ok |
| U2 | 4 | NC | nc | - | ? |  | nc |
| U2 | 5 | VOUT | supply_out | +3V3 | 3.23..3.37 |  | ok |
| U3 | 1 | I/O1 | bus | USB_DP | ? |  | ok |
| U3 | 2 | GND | ground | GND | 0 |  | ok |
| U3 | 3 | I/O2 | bus | USB_DN | ? |  | ok |
| U3 | 4 | I/O2 | bus | USB_DN | ? |  | ok |
| U3 | 5 | VBUS | supply | VBUS | 4.75..5.5 | min 0 max 5.5 abs 6 | ok |
| U3 | 6 | I/O1 | bus | USB_DP | ? |  | ok |

## Spec sources

- `examples/usb-uart/specs/KT-0603G.yaml` (KT-0603G): research/KT-0603G.pdf (sha256 8696d2d2ac15...), Hubei KENTO KT-0603G spec for approval rev A.0 (LCSC C12624): Absolute Maximum Ratings, Electrical Optical Characteristics
- `examples/usb-uart/specs/KT-0603R.yaml` (KT-0603R): research/KT-0603R.pdf (sha256 a3bac1cc9c59...), Hubei KENTO KT-0603R spec for approval rev A.0 (2018-12-06): 4. Absolute Maximum Ratings, 5. Electrical Optical Characteristics, 6.2 Vf bins
- `examples/usb-uart/specs/nSMD075.yaml` (nSMD075): research/nSMD075.pdf (sha256 986063e150e6...), PTC resettable fuse nSMD series (LCSC C70078): electrical characteristics table (nSMD075 row), Ihold vs temperature table
- `examples/usb-uart/specs/TYPE-C-31-M-12.yaml` (TYPE-C-31-M-12): research/TYPE-C-31-M-12.pdf (sha256 6ae33d50ac47...), Korean Hroparts TYPE-C-31-M-12 drawing (LCSC C165948); pin names follow the USB Type-C receptacle pinout
- `examples/usb-uart/specs/Header-1x08.yaml` (PZ254V-11-08P): Generic 1x8 2.54 mm pin header (XFCN PZ254V-11-08P, LCSC C492407); no electrical limits used by ERC
- `examples/usb-uart/specs/CH340C.yaml` (CH340C): research/CH340C.pdf (sha256 5cb6dc879dd5...), WCH CH340 datasheet V3C (LCSC C84681): 4. Pin (SOP16 column), 5.1 power, 6.1 Absolute Maximum, 6.3 3.3V Electrical Parameters
- `examples/usb-uart/specs/RT9013-33.yaml` (RT9013-33GB): research/RT9013-33GB.pdf (sha256 779688f55e44...), Richtek DS9013-10 (Apr 2011, LCSC C47773): Functional Pin Description (SOT-23-5), Absolute Maximum Ratings, Recommended Operating Conditions, Electrical Characteristics
- `examples/usb-uart/specs/USBLC6-2SC6.yaml` (USBLC6-2SC6): research/USBLC6-2SC6.pdf (sha256 8ba7ab4ec178...), ST USBLC6-2 Doc ID 11265 Rev 5 (Oct 2011, LCSC C7519): pinout figure, Table 1 Absolute ratings, Table 2 Electrical characteristics
