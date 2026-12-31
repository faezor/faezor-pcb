# Voltage-domain ERC — imaging-radar

0 error(s), 3 warning(s). Ambient 40 °C. Specs: `specs/parts/`.

## Findings

| sev | code | where | detail |
|---|---|---|---|
| WARN | CONN_LOAD_UNDECLARED | J11.14 | CAM_2V8 from U42 leaves the board on J11.14 (14) with no declared load: U42 can supply 250 mA in total (rated 250 mA, thermal 690 mA: Tj 125 °C at 40 °C ambient, θJA 193.4 °C/W -> 440 mW; (3.38 - 2.74) V across it); this board uses 0 mA of it, so 250 mA are left for what is connected. Declare the current drawn there in erc.yaml connector_loads (J11.14: <mA>; 0 if nothing draws from it) and state the real available current |
| WARN | CONN_LOAD_UNDECLARED | J11.21 | CAM_2V8 from U42 leaves the board on J11.21 (21) with no declared load: U42 can supply 250 mA in total (rated 250 mA, thermal 690 mA: Tj 125 °C at 40 °C ambient, θJA 193.4 °C/W -> 440 mW; (3.38 - 2.74) V across it); this board uses 0 mA of it, so 250 mA are left for what is connected. Declare the current drawn there in erc.yaml connector_loads (J11.21: <mA>; 0 if nothing draws from it) and state the real available current |
| WARN | CONN_LOAD_UNDECLARED | J11.15 | CAM_1V5 from U43 leaves the board on J11.15 (15) with no declared load: U43 can supply 228 mA in total (rated 250 mA, thermal 228 mA: Tj 125 °C at 40 °C ambient, θJA 193.4 °C/W -> 440 mW; (3.38 - 1.46) V across it); this board uses 0 mA of it, so 228 mA are left for what is connected. Declare the current drawn there in erc.yaml connector_loads (J11.15: <mA>; 0 if nothing draws from it) and state the real available current |
| INFO | REG_HEADROOM | U2 | load 5341.7 mA = 89 % of 6000 mA  [waived: 5.2 A is the sum of all 12 radar bucks' peak input currents at once; the 6 A rating still covers it] |
| INFO | THERMAL | U2 | Tj 259 °C > 150 °C (P 3727 mW, θJA 58.7 °C/W, Ta 40 °C)  [waived: verc uses the sum of peak ratings (5.2 A); average load about 1.7 A -> Tj about 108 C at 40 C ambient] |
| INFO | THERMAL | U8 | Tj 155 °C > 105 °C (P 5652 mW, θJA 20.3 °C/W, Ta 40 °C)  [waived: average 1.75 W (DS Table 7-4), not 5.5 W of peak ratings; needs its stick-on heat sink HSB01-080808: Tj about 80 C at 25 C, 95 C at 40 C ambient with it, about 145 C at 40 C without] |
| INFO | OUTPUT_CONFLICT | U10 | net R1_NRESET driven by several outputs: [('U10', '6'), ('U11', '6'), ('U9', '9')]  [waived: open-drain PG outputs wired-AND on R1_NRESET (one pull-up)] |
| INFO | THERMAL | U13 | Tj 155 °C > 105 °C (P 5652 mW, θJA 20.3 °C/W, Ta 40 °C)  [waived: average 1.75 W (DS Table 7-4), not 5.5 W of peak ratings; needs its stick-on heat sink HSB01-080808: Tj about 80 C at 25 C, 95 C at 40 C ambient with it, about 145 C at 40 C without] |
| INFO | OUTPUT_CONFLICT | U14 | net R2_NRESET driven by several outputs: [('U14', '9'), ('U15', '6'), ('U16', '6')]  [waived: open-drain PG outputs wired-AND on R2_NRESET (one pull-up)] |
| INFO | THERMAL | U18 | Tj 155 °C > 105 °C (P 5652 mW, θJA 20.3 °C/W, Ta 40 °C)  [waived: average 1.75 W (DS Table 7-4), not 5.5 W of peak ratings; needs its stick-on heat sink HSB01-080808: Tj about 80 C at 25 C, 95 C at 40 C ambient with it, about 145 C at 40 C without] |
| INFO | OUTPUT_CONFLICT | U19 | net R3_NRESET driven by several outputs: [('U19', '9'), ('U20', '6'), ('U21', '6')]  [waived: open-drain PG outputs wired-AND on R3_NRESET (one pull-up)] |
| INFO | THERMAL | U23 | Tj 155 °C > 105 °C (P 5652 mW, θJA 20.3 °C/W, Ta 40 °C)  [waived: average 1.75 W (DS Table 7-4), not 5.5 W of peak ratings; needs its stick-on heat sink HSB01-080808: Tj about 80 C at 25 C, 95 C at 40 C ambient with it, about 145 C at 40 C without] |
| INFO | OUTPUT_CONFLICT | U24 | net R4_NRESET driven by several outputs: [('U24', '9'), ('U25', '6'), ('U26', '6')]  [waived: open-drain PG outputs wired-AND on R4_NRESET (one pull-up)] |
| INFO | INPUT_MAX | U34.H1 | VREFDQ on DDR_VREF reaches 1.37 V > operating max 0.672 V (0.51*VDD)  [waived: ratiometric 1k/1k divider: VREFDQ = 0.495..0.505 x VDD, limit 0.51 x VDD] |
| INFO | INPUT_MAX | U34.M8 | VREFCA on DDR_VREF reaches 1.37 V > operating max 0.672 V (0.51*VDD)  [waived: ratiometric 1k/1k divider: VREFCA = 0.495..0.505 x VDD, limit 0.51 x VDD] |

## Rails (power budget)

| rail | source | V | load mA | rated mA | use | nets |
|---|---|---|---|---|---|---|
| 12V_IN | external | 9..24 | 0.0 | - |  | 12V_IN |
| 1V0_FPGA | U29 (R196=20000 / R197=30000) | 0.98..1.02 | 1200.0 | 4000 | 30 % | 1V0_FPGA, 1V0_FPGA_SW |
| 1V35 | U31 (R206=37400 / R207=30100) | 1.32..1.37 | 400.0 | 2000 | 20 % | 1V35, 1V35_SW |
| 1V8_FPGA | U30 (R201=60400 / R202=30100) | 1.77..1.84 | 300.0 | 2000 | 15 % | 1V8_FPGA, 1V8_FPGA_SW |
| 2V5 | U32 (R210=95300 / R211=30100) | 2.45..2.55 | 100.0 | 2000 | 5 % | 2V5, 2V5_SW |
| 3V3 | U3 (R8=100000 / R9=43200) | 3.25..3.38 | 2168.4 | 6000 | 36 % | 3V3, BUCK33_SW, R3_VIO, R4_VIO, R1_VIO, R2_VIO, PHY_VDDIO |
| 5V_RF | U2 (R3=100000 / R4=24900) | 4.92..5.12 | 5341.7 | 6000 | 89 % | 5V_RF, BUCK5_SW |
| CAM_1V5 | U43 | 1.46..1.54 | 0.0 | 250 | 0 % | CAM_1V5, CAM_DVDD |
| CAM_2V8 | U42 | 2.74..2.86 | 0.0 | 250 | 0 % | CAM_2V8, CAM_AVDD |
| CLKBUF_1V8 | U5 | 1.76..1.84 | 43.0 | 250 | 17 % | CLKBUF_1V8 |
| FT_VD10 | external | 0.9..1.1 | 0.0 | - |  | FT_VD10, FT_AVDD |
| HD_3V3 | U37 | 3.23..3.37 | 0.0 | 250 | 0 % | HD_3V3 |
| OSC_1V8 | U4 | 1.76..1.84 | 2.0 | 250 | 1 % | OSC_1V8, OSC_ST |
| PDA_VAUX | external | 3..16 | 0.0 | - |  | PDA_VAUX |
| R1_1V0 | U9 (R244=21000 / R21=30100) | 0.998..1.04 | 2500.0 | 4000 | 62 % | R1_1V0, R1_1V0_L, R1_1V0_DMB, R1_1V0_SW, R1_1V0_DMP |
| R1_1V2_L | U10 (R24=30100 / R25=27000) | 1.24..1.29 | 1000.0 | 2000 | 50 % | R1_1V2_L, R1_1V2_SW, R1_1V2, R1_V12 |
| R1_1V8_L | U11 (R28=62000 / R29=30100) | 1.8..1.87 | 850.0 | 2000 | 42 % | R1_1V8_L, R1_1V8_SW, R1_1V8, R1_V18 |
| R2_1V0 | U14 (R245=21000 / R65=30100) | 0.998..1.04 | 2500.0 | 4000 | 62 % | R2_1V0, R2_1V0_L, R2_1V0_DMB, R2_1V0_SW, R2_1V0_DMP |
| R2_1V2_L | U15 (R68=30100 / R69=27000) | 1.24..1.29 | 1000.0 | 2000 | 50 % | R2_1V2_L, R2_1V2_SW, R2_1V2, R2_V12 |
| R2_1V8_L | U16 (R72=62000 / R73=30100) | 1.8..1.87 | 850.0 | 2000 | 42 % | R2_1V8_L, R2_1V8_SW, R2_1V8, R2_V18 |
| R3_1V0 | U19 (R246=21000 / R109=30100) | 0.998..1.04 | 2500.0 | 4000 | 62 % | R3_1V0, R3_1V0_L, R3_1V0_DMB, R3_1V0_SW, R3_1V0_DMP |
| R3_1V2_L | U20 (R112=30100 / R113=27000) | 1.24..1.29 | 1000.0 | 2000 | 50 % | R3_1V2_L, R3_1V2_SW, R3_1V2, R3_V12 |
| R3_1V8_L | U21 (R116=62000 / R117=30100) | 1.8..1.87 | 850.0 | 2000 | 42 % | R3_1V8_L, R3_1V8_SW, R3_1V8, R3_V18 |
| R4_1V0 | U24 (R247=21000 / R153=30100) | 0.998..1.04 | 2500.0 | 4000 | 62 % | R4_1V0, R4_1V0_L, R4_1V0_DMB, R4_1V0_SW, R4_1V0_DMP |
| R4_1V2_L | U25 (R156=30100 / R157=27000) | 1.24..1.29 | 1000.0 | 2000 | 50 % | R4_1V2_L, R4_1V2_SW, R4_1V2, R4_V12 |
| R4_1V8_L | U26 (R160=62000 / R161=30100) | 1.8..1.87 | 850.0 | 2000 | 42 % | R4_1V8_L, R4_1V8_SW, R4_1V8, R4_V18 |
| VIN_12 | external | 8.85..24 | 4450.7 | - |  | VIN_12 |
| VIN_F | external | 8.95..24 | 0.1 | - |  | VIN_F |

### Loads

| rail | net | ref.pin | mA |
|---|---|---|---|
| 1V0_FPGA | 1V0_FPGA | U28.H10 | 1200.00 |
| 1V35 | 1V35 | U28.AA7 | 150.00 |
| 1V35 | 1V35 | U34.A1 | 250.00 |
| 1V8_FPGA | 1V8_FPGA | U28.H12 | 300.00 |
| 2V5 | 2V5 | U28.G19 | 100.00 |
| 3V3 | 3V3 | U28.A17 | 150.00 |
| 3V3 | 3V3 | U29.2 | 0.03 |
| 3V3 | 3V3 | U30.1 | 0.04 |
| 3V3 | 3V3 | U31.1 | 0.04 |
| 3V3 | 3V3 | U32.1 | 0.04 |
| 3V3 | 3V3 | U33.8 | 25.00 |
| 3V3 | 3V3 | U35.14 | 10.00 |
| 3V3 | 3V3 | U35.20 | 185.00 |
| 3V3 | 3V3 | U35.24 | 185.00 |
| 3V3 | 3V3 | U35.38 | 185.00 |
| 3V3 | 3V3 | U35.49 | 10.00 |
| 3V3 | 3V3 | U35.59 | 10.00 |
| 3V3 | 3V3 | U35.68 | 10.00 |
| 3V3 | 3V3 | U41.8 | 1.60 |
| 3V3 | 3V3 | U44.11 | 63.00 |
| 3V3 | 3V3 | U45.3 | 55.00 |
| 3V3 | 3V3 | U46.5 | 5.00 |
| 3V3 | 3V3 | U7.5 | 5.00 |
| 3V3 | 3V3 | X2.4 | 10.00 |
| 3V3 | 3V3 | U4.in | 2.02 |
| 3V3 | 3V3 | U5.in | 43.02 |
| 3V3 | 3V3 | U29.in | 459.50 |
| 3V3 | 3V3 | U30.in | 199.92 |
| 3V3 | 3V3 | U31.in | 198.81 |
| 3V3 | 3V3 | U32.in | 92.34 |
| 3V3 | 3V3 | U42.in | 0.03 |
| 3V3 | 3V3 | U43.in | 0.03 |
| 3V3 | R3_VIO | U18.H1 | 50.00 |
| 3V3 | R3_VIO | U22.8 | 10.00 |
| 3V3 | R4_VIO | U23.H1 | 50.00 |
| 3V3 | R4_VIO | U27.8 | 10.00 |
| 3V3 | R1_VIO | U12.8 | 10.00 |
| 3V3 | R1_VIO | U8.H1 | 50.00 |
| 3V3 | R2_VIO | U13.H1 | 50.00 |
| 3V3 | R2_VIO | U17.8 | 10.00 |
| 3V3 | PHY_VDDIO | U44.34 | 23.00 |
| 5V_RF | 5V_RF | U10.1 | 0.04 |
| 5V_RF | 5V_RF | U11.1 | 0.04 |
| 5V_RF | 5V_RF | U14.2 | 0.03 |
| 5V_RF | 5V_RF | U15.1 | 0.04 |
| 5V_RF | 5V_RF | U16.1 | 0.04 |
| 5V_RF | 5V_RF | U19.2 | 0.03 |
| 5V_RF | 5V_RF | U20.1 | 0.04 |
| 5V_RF | 5V_RF | U21.1 | 0.04 |
| 5V_RF | 5V_RF | U24.2 | 0.03 |
| 5V_RF | 5V_RF | U25.1 | 0.04 |
| 5V_RF | 5V_RF | U26.1 | 0.04 |
| 5V_RF | 5V_RF | U36.30 | 1.00 |
| 5V_RF | 5V_RF | U9.2 | 0.03 |
| 5V_RF | 5V_RF | U9.in | 644.38 |
| 5V_RF | 5V_RF | U10.in | 309.75 |
| 5V_RF | 5V_RF | U11.in | 380.94 |
| 5V_RF | 5V_RF | U14.in | 644.38 |
| 5V_RF | 5V_RF | U15.in | 309.75 |
| 5V_RF | 5V_RF | U16.in | 380.94 |
| 5V_RF | 5V_RF | U19.in | 644.38 |
| 5V_RF | 5V_RF | U20.in | 309.75 |
| 5V_RF | 5V_RF | U21.in | 380.94 |
| 5V_RF | 5V_RF | U24.in | 644.38 |
| 5V_RF | 5V_RF | U25.in | 309.75 |
| 5V_RF | 5V_RF | U26.in | 380.94 |
| 5V_RF | 5V_RF | U37.in | 0.03 |
| CLKBUF_1V8 | CLKBUF_1V8 | U47.5 | 4.00 |
| CLKBUF_1V8 | CLKBUF_1V8 | U48.5 | 4.00 |
| CLKBUF_1V8 | CLKBUF_1V8 | U49.5 | 4.00 |
| CLKBUF_1V8 | CLKBUF_1V8 | U50.5 | 4.00 |
| CLKBUF_1V8 | CLKBUF_1V8 | U6.12 | 9.00 |
| CLKBUF_1V8 | CLKBUF_1V8 | U6.5 | 9.00 |
| CLKBUF_1V8 | CLKBUF_1V8 | U6.8 | 9.00 |
| OSC_1V8 | OSC_1V8 | X1.4 | 2.00 |
| R1_1V0 | R1_1V0 | U8.H16 | 1250.00 |
| R1_1V0 | R1_1V0 | U8.J16 | 1250.00 |
| R1_1V2_L | R1_V12 | U8.E1 | 1000.00 |
| R1_1V8_L | R1_V18 | U8.M16 | 850.00 |
| R2_1V0 | R2_1V0 | U13.H16 | 1250.00 |
| R2_1V0 | R2_1V0 | U13.J16 | 1250.00 |
| R2_1V2_L | R2_V12 | U13.E1 | 1000.00 |
| R2_1V8_L | R2_V18 | U13.M16 | 850.00 |
| R3_1V0 | R3_1V0 | U18.H16 | 1250.00 |
| R3_1V0 | R3_1V0 | U18.J16 | 1250.00 |
| R3_1V2_L | R3_V12 | U18.E1 | 1000.00 |
| R3_1V8_L | R3_V18 | U18.M16 | 850.00 |
| R4_1V0 | R4_1V0 | U23.H16 | 1250.00 |
| R4_1V0 | R4_1V0 | U23.J16 | 1250.00 |
| R4_1V2_L | R4_V12 | U23.E1 | 1000.00 |
| R4_1V8_L | R4_V18 | U23.M16 | 850.00 |
| VIN_12 | VIN_12 | U2.8 | 0.02 |
| VIN_12 | VIN_12 | U3.8 | 0.02 |
| VIN_12 | VIN_12 | U2.in | 3509.29 |
| VIN_12 | VIN_12 | U3.in | 941.40 |
| VIN_F | VIN_F | U1.6 | 0.13 |

### Beads / series inductors

| ref | from | to | mA | DCR Ω | drop mV | rated mA |
|---|---|---|---|---|---|---|
| FB5 | FT_VD10 | FT_AVDD | 0.0 | 0 | 0.0 | - |
| L1 | 5V_RF | BUCK5_SW | 0.0 | 0 | 0.0 | - |
| L2 | 3V3 | BUCK33_SW | 0.0 | 0 | 0.0 | - |
| FB1 | 3V3 | R3_VIO | 60.0 | 0 | 0.0 | - |
| FB2 | 3V3 | R4_VIO | 60.0 | 0 | 0.0 | - |
| FB3 | 3V3 | R1_VIO | 60.0 | 0 | 0.0 | - |
| FB4 | 3V3 | R2_VIO | 60.0 | 0 | 0.0 | - |
| FB7 | 3V3 | PHY_VDDIO | 23.0 | 0 | 0.0 | - |
| R298 | OSC_1V8 | OSC_ST | 0.0 | 0 | 0.0 | - |
| L4 | R1_1V0 | R1_1V0_L | 0.0 | 0 | 0.0 | - |
| R252 | R1_1V0 | R1_1V0_DMB | 0.0 | 0.1 | 0.0 | - |
| L3 | R1_1V0_L | R1_1V0_SW | 0.0 | 0 | 0.0 | - |
| R248 | R1_1V0_L | R1_1V0_DMP | 0.0 | 0.1 | 0.0 | - |
| L5 | R1_1V2_L | R1_1V2_SW | 0.0 | 0 | 0.0 | - |
| L6 | R1_1V2_L | R1_1V2 | 1000.0 | 0 | 0.0 | - |
| R33 | R1_1V2 | R1_V12 | 1000.0 | 0.03 | 30.0 | - |
| L7 | R1_1V8_L | R1_1V8_SW | 0.0 | 0 | 0.0 | - |
| L8 | R1_1V8_L | R1_1V8 | 850.0 | 0 | 0.0 | - |
| R34 | R1_1V8 | R1_V18 | 850.0 | 0.03 | 25.5 | - |
| L10 | R2_1V0 | R2_1V0_L | 0.0 | 0 | 0.0 | - |
| R253 | R2_1V0 | R2_1V0_DMB | 0.0 | 0.1 | 0.0 | - |
| L9 | R2_1V0_L | R2_1V0_SW | 0.0 | 0 | 0.0 | - |
| R249 | R2_1V0_L | R2_1V0_DMP | 0.0 | 0.1 | 0.0 | - |
| L11 | R2_1V2_L | R2_1V2_SW | 0.0 | 0 | 0.0 | - |
| L12 | R2_1V2_L | R2_1V2 | 1000.0 | 0 | 0.0 | - |
| R77 | R2_1V2 | R2_V12 | 1000.0 | 0.03 | 30.0 | - |
| L13 | R2_1V8_L | R2_1V8_SW | 0.0 | 0 | 0.0 | - |
| L14 | R2_1V8_L | R2_1V8 | 850.0 | 0 | 0.0 | - |
| R78 | R2_1V8 | R2_V18 | 850.0 | 0.03 | 25.5 | - |
| L16 | R3_1V0 | R3_1V0_L | 0.0 | 0 | 0.0 | - |
| R254 | R3_1V0 | R3_1V0_DMB | 0.0 | 0.1 | 0.0 | - |
| L15 | R3_1V0_L | R3_1V0_SW | 0.0 | 0 | 0.0 | - |
| R250 | R3_1V0_L | R3_1V0_DMP | 0.0 | 0.1 | 0.0 | - |
| L17 | R3_1V2_L | R3_1V2_SW | 0.0 | 0 | 0.0 | - |
| L18 | R3_1V2_L | R3_1V2 | 1000.0 | 0 | 0.0 | - |
| R121 | R3_1V2 | R3_V12 | 1000.0 | 0.03 | 30.0 | - |
| L19 | R3_1V8_L | R3_1V8_SW | 0.0 | 0 | 0.0 | - |
| L20 | R3_1V8_L | R3_1V8 | 850.0 | 0 | 0.0 | - |
| R122 | R3_1V8 | R3_V18 | 850.0 | 0.03 | 25.5 | - |
| L22 | R4_1V0 | R4_1V0_L | 0.0 | 0 | 0.0 | - |
| R255 | R4_1V0 | R4_1V0_DMB | 0.0 | 0.1 | 0.0 | - |
| L21 | R4_1V0_L | R4_1V0_SW | 0.0 | 0 | 0.0 | - |
| R251 | R4_1V0_L | R4_1V0_DMP | 0.0 | 0.1 | 0.0 | - |
| L23 | R4_1V2_L | R4_1V2_SW | 0.0 | 0 | 0.0 | - |
| L24 | R4_1V2_L | R4_1V2 | 1000.0 | 0 | 0.0 | - |
| R165 | R4_1V2 | R4_V12 | 1000.0 | 0.03 | 30.0 | - |
| L25 | R4_1V8_L | R4_1V8_SW | 0.0 | 0 | 0.0 | - |
| L26 | R4_1V8_L | R4_1V8 | 850.0 | 0 | 0.0 | - |
| R166 | R4_1V8 | R4_V18 | 850.0 | 0.03 | 25.5 | - |
| L27 | 1V0_FPGA | 1V0_FPGA_SW | 0.0 | 0 | 0.0 | - |
| L28 | 1V8_FPGA | 1V8_FPGA_SW | 0.0 | 0 | 0.0 | - |
| L29 | 1V35 | 1V35_SW | 0.0 | 0 | 0.0 | - |
| L30 | 2V5 | 2V5_SW | 0.0 | 0 | 0.0 | - |
| FB6 | CAM_2V8 | CAM_AVDD | 0.0 | 0 | 0.0 | - |
| R268 | CAM_1V5 | CAM_DVDD | 0.0 | 0 | 0.0 | - |

## Thermal budget

| ref | part | P mW | basis | θJA °C/W | Tj °C | limit °C | |
|---|---|---|---|---|---|---|---|
| Q1 | CSD18532Q5B | 0 | Σ V·I_max of supply pins | 50 | 40 | 150 | ok |
| U1 | LM74700QDBVRQ1 | 3 | Σ V·I_max of supply pins | 189.8 | 41 | 150 | ok |
| U2 | LM61460AANRJRR | 3727 | 27330 mW out @ η 0.88 | 58.7 | 259 | 150 | WAIVED |
| U3 | LM61460AANRJRR | 1000 | 7332 mW out @ η 0.88 | 58.7 | 99 | 150 | ok |
| U4 | LP5907MFX-1.8/NOPB | 3 | (3.38-1.76) V x 2 mA | 193.4 | 41 | 125 | ok |
| U5 | LP5907MFX-1.8/NOPB | 70 | (3.38-1.76) V x 43 mA | 193.4 | 53 | 125 | ok |
| U6 | LMK1C1106PWR | 50 | Σ V·I_max of supply pins | 114.4 | 46 | 150 | ok |
| U7 | SN74LV1T34DBVR | 17 | Σ V·I_max of supply pins | 278 | 45 | 150 | ok |
| U8 | IWR6843ARQGALPR | 5652 | Σ V·I_max of supply pins | 20.3 | 155 | 105 | WAIVED |
| U9 | TPS62810QWRWYRQ1 | 570 | 2597 mW out @ η 0.82 | 71.1 | 81 | 150 | ok |
| U10 | TPS628502DRLR | 228 | 1294 mW out @ η 0.85 | 110 | 65 | 150 | ok |
| U11 | TPS628502DRLR | 281 | 1592 mW out @ η 0.85 | 110 | 71 | 150 | ok |
| U13 | IWR6843ARQGALPR | 5652 | Σ V·I_max of supply pins | 20.3 | 155 | 105 | WAIVED |
| U14 | TPS62810QWRWYRQ1 | 570 | 2597 mW out @ η 0.82 | 71.1 | 81 | 150 | ok |
| U15 | TPS628502DRLR | 228 | 1294 mW out @ η 0.85 | 110 | 65 | 150 | ok |
| U16 | TPS628502DRLR | 281 | 1592 mW out @ η 0.85 | 110 | 71 | 150 | ok |
| U18 | IWR6843ARQGALPR | 5652 | Σ V·I_max of supply pins | 20.3 | 155 | 105 | WAIVED |
| U19 | TPS62810QWRWYRQ1 | 570 | 2597 mW out @ η 0.82 | 71.1 | 81 | 150 | ok |
| U20 | TPS628502DRLR | 228 | 1294 mW out @ η 0.85 | 110 | 65 | 150 | ok |
| U21 | TPS628502DRLR | 281 | 1592 mW out @ η 0.85 | 110 | 71 | 150 | ok |
| U23 | IWR6843ARQGALPR | 5652 | Σ V·I_max of supply pins | 20.3 | 155 | 105 | WAIVED |
| U24 | TPS62810QWRWYRQ1 | 570 | 2597 mW out @ η 0.82 | 71.1 | 81 | 150 | ok |
| U25 | TPS628502DRLR | 228 | 1294 mW out @ η 0.85 | 110 | 65 | 150 | ok |
| U26 | TPS628502DRLR | 281 | 1592 mW out @ η 0.85 | 110 | 71 | 150 | ok |
| U29 | TPS62810QWRWYRQ1 | 269 | 1224 mW out @ η 0.82 | 71.1 | 59 | 150 | ok |
| U30 | TPS628502DRLR | 97 | 552 mW out @ η 0.85 | 110 | 51 | 150 | ok |
| U31 | TPS628502DRLR | 97 | 549 mW out @ η 0.85 | 110 | 51 | 150 | ok |
| U32 | TPS628502DRLR | 45 | 255 mW out @ η 0.85 | 110 | 45 | 150 | ok |
| U37 | LP5907MFX-3.3/NOPB | 0 | (5.12-3.23) V x 0 mA | 193.4 | 40 | 125 | ok |
| U42 | LP5907MFX-2.8/NOPB | 0 | (3.38-2.74) V x 0 mA | 193.4 | 40 | 125 | ok |
| U43 | LP5907MFX-1.5/NOPB | 0 | (3.38-1.46) V x 0 mA | 193.4 | 40 | 125 | ok |
| U45 | TCAN3414DR | 186 | Σ V·I_max of supply pins | 114.4 | 61 | 150 | ok |
| U46 | SN74LV1T34DBVR | 17 | Σ V·I_max of supply pins | 278 | 45 | 150 | ok |
| U47 | SN74LVC1G34DCKR | 7 | Σ V·I_max of supply pins | 371.0 | 43 | 150 | ok |
| U48 | SN74LVC1G34DCKR | 7 | Σ V·I_max of supply pins | 371.0 | 43 | 150 | ok |
| U49 | SN74LVC1G34DCKR | 7 | Σ V·I_max of supply pins | 371.0 | 43 | 150 | ok |
| U50 | SN74LVC1G34DCKR | 7 | Σ V·I_max of supply pins | 371.0 | 43 | 150 | ok |

## Rails against absolute maxima

| rail | max V | lowest abs max | pin | TVS | |
|---|---|---|---|---|---|
| 12V_IN | 24.00 | - | - | - | ok |
| VIN_F | 24.00 | 65 | U1.6 | D1 | ok |
| VIN_12 | 24.00 | 42 | U2.12 | - | ok |
| PDA_VAUX | 16.00 | - | - | - | ok |
| FT_VD10 | 1.10 | 1.4 | U35.3 | - | ok |
| 5V_RF | 5.12 | 6 | U36.30 | - | ok |
| 3V3 | 3.38 | 3.6 | U28.A17 | - | ok |
| OSC_1V8 | 1.84 | - | - | - | ok |
| CLKBUF_1V8 | 1.84 | 3.6 | U6.12 | - | ok |
| R1_1V0 | 1.04 | 1.4 | U8.G16 | - | ok |
| R1_1V2_L | 1.29 | 1.4 | U8.A5 | - | ok |
| R1_1V8_L | 1.87 | 2 | U8.A12 | - | ok |
| R2_1V0 | 1.04 | 1.4 | U13.G16 | - | ok |
| R2_1V2_L | 1.29 | 1.4 | U13.A5 | - | ok |
| R2_1V8_L | 1.87 | 2 | U13.A12 | - | ok |
| R3_1V0 | 1.04 | 1.4 | U18.G16 | - | ok |
| R3_1V2_L | 1.29 | 1.4 | U18.A5 | - | ok |
| R3_1V8_L | 1.87 | 2 | U18.A12 | - | ok |
| R4_1V0 | 1.04 | 1.4 | U23.G16 | - | ok |
| R4_1V2_L | 1.29 | 1.4 | U23.A5 | - | ok |
| R4_1V8_L | 1.87 | 2 | U23.A12 | - | ok |
| 1V0_FPGA | 1.02 | 1.1 | U28.H10 | - | ok |
| 1V8_FPGA | 1.84 | 2 | U28.H12 | - | ok |
| 1V35 | 1.37 | 1.975 | U34.A1 | - | ok |
| 2V5 | 2.55 | 3.6 | U28.G19 | - | ok |
| HD_3V3 | 3.37 | 4 | U36.8 | - | ok |
| CAM_2V8 | 2.86 | - | - | - | ok |
| CAM_1V5 | 1.54 | - | - | - | ok |

## Power out through connectors

Regulator outputs that leave the board (declared in erc.yaml `connector_loads`; the regulator's total capacity is the lower of its rating and its thermal limit at the worst-case input and ambient).

| pin | rail | source | declared mA | rated mA | thermal mA | board's own mA | left mA | |
|---|---|---|---|---|---|---|---|---|
| J11.14 (14) | CAM_2V8 | U42 | UNDECLARED | 250 | 690 | 0 | 250 | Tj 125 °C at 40 °C ambient, θJA 193.4 °C/W -> 440 mW; (3.38 - 2.74) V across it |
| J11.21 (21) | CAM_2V8 | U42 | UNDECLARED | 250 | 690 | 0 | 250 | Tj 125 °C at 40 °C ambient, θJA 193.4 °C/W -> 440 mW; (3.38 - 2.74) V across it |
| J11.15 (15) | CAM_1V5 | U43 | UNDECLARED | 250 | 228 | 0 | 228 | Tj 125 °C at 40 °C ambient, θJA 193.4 °C/W -> 440 mW; (3.38 - 1.46) V across it |

## Per-pin table

| ref | pin | name | type | net | V | limit | status |
|---|---|---|---|---|---|---|---|
| C368 | 1 | + | passive | 1V0_FPGA | 0.98..1.02 |  | ok |
| C368 | 2 | - | passive | GND | 0 |  | ok |
| D1 | 1 | A1 | passive | VIN_F | 8.95..24 |  | ok |
| D1 | 2 | A2 | passive | GND | 0 |  | ok |
| D2 | 1 | K | passive | GND | 0 |  | ok |
| D2 | 2 | A | passive | LED0_A | 0..3.38 |  | ok |
| D3 | 1 | K | passive | GND | 0 |  | ok |
| D3 | 2 | A | passive | LED1_A | 0..3.38 |  | ok |
| D4 | 1 | K | passive | GND | 0 |  | ok |
| D4 | 2 | A | passive | LED2_A | 0..3.38 |  | ok |
| D5 | 1 | K | passive | GND | 0 |  | ok |
| D5 | 2 | A | passive | LED3_A | 0..3.38 |  | ok |
| D6 | 1 | K | passive | GND | 0 |  | ok |
| D6 | 2 | A | passive | PWR_LED_A | 3.25..3.38 |  | ok |
| D7 | 1 | K | passive | VIN_12 | 8.85..24 |  | ok |
| D7 | 2 | A | passive | PDA_VAUX | 3..16 |  | ok |
| D8 | 1 | K | passive | PDA_VTREF | 0..3.18 |  | ok |
| D8 | 2 | A | passive | 3V3 | 3.25..3.38 |  | ok |
| D9 | 1 | IO1 | passive | T1_P | 0 |  | ok |
| D9 | 2 | IO2 | passive | T1_N | 0 |  | ok |
| D9 | 3 | GND | ground | GND | 0 |  | ok |
| D10 | 1 | K1 | passive | CAN_H | ? |  | ok |
| D10 | 2 | K2 | passive | CAN_L | ? |  | ok |
| D10 | 3 | CC | ground | GND | 0 |  | ok |
| F1 | 1 | 1 | passive | 12V_IN | 9..24 |  | ok |
| F1 | 2 | 2 | passive | VIN_F | 8.95..24 |  | ok |
| H5 | 1 | 1 | passive | GND | 0 |  | ok |
| H6 | 1 | 1 | passive | GND | 0 |  | ok |
| H7 | 1 | 1 | passive | GND | 0 |  | ok |
| H8 | 1 | 1 | passive | GND | 0 |  | ok |
| H9 | 1 | 1 | passive | GND | 0 |  | ok |
| H10 | 1 | 1 | passive | GND | 0 |  | ok |
| H11 | 1 | 1 | passive | GND | 0 |  | ok |
| H12 | 1 | 1 | passive | GND | 0 |  | ok |
| J1 | 1 | 1 | passive | 12V_IN | 9..24 |  | ok |
| J1 | 2 | 2 | passive | GND | 0 |  | ok |
| J1 | 3 | 3 | passive | CAN_L | ? |  | ok |
| J1 | 4 | 4 | passive | CAN_H | ? |  | ok |
| J1 | 5 | 5 | passive | T1_N | 0 |  | ok |
| J1 | 6 | 6 | passive | T1_P | 0 |  | ok |
| J7 | A1 | GND | passive | GND | 0 |  | ok |
| J7 | A2 | TX1+ | passive | C_TX1_P | ? |  | ok |
| J7 | A3 | TX1- | passive | C_TX1_N | ? |  | ok |
| J7 | A4 | VBUS | passive | VBUS_C | 0 |  | ok |
| J7 | A5 | CC1 | passive | C_CC1 | ? |  | ok |
| J7 | A6 | D+ | passive | USB_DP | ? |  | ok |
| J7 | A7 | D- | passive | USB_DM | ? |  | ok |
| J7 | A8 | SBU1 | passive | - | ? |  | nc |
| J7 | A9 | VBUS | passive | VBUS_C | 0 |  | ok |
| J7 | A10 | RX2- | passive | C_RX2_N | ? |  | ok |
| J7 | A11 | RX2+ | passive | C_RX2_P | ? |  | ok |
| J7 | A12 | GND | passive | GND | 0 |  | ok |
| J7 | B1 | GND | passive | GND | 0 |  | ok |
| J7 | B2 | TX2+ | passive | C_TX2_P | ? |  | ok |
| J7 | B3 | TX2- | passive | C_TX2_N | ? |  | ok |
| J7 | B4 | VBUS | passive | VBUS_C | 0 |  | ok |
| J7 | B5 | CC2 | passive | C_CC2 | ? |  | ok |
| J7 | B6 | D+ | passive | USB_DP | ? |  | ok |
| J7 | B7 | D- | passive | USB_DM | ? |  | ok |
| J7 | B8 | SBU2 | passive | - | ? |  | nc |
| J7 | B9 | VBUS | passive | VBUS_C | 0 |  | ok |
| J7 | B10 | RX1- | passive | C_RX1_N | ? |  | ok |
| J7 | B11 | RX1+ | passive | C_RX1_P | ? |  | ok |
| J7 | B12 | GND | passive | GND | 0 |  | ok |
| J7 | SH | SHIELD | passive | GND | 0 |  | ok |
| J10 | 1 | 1 | passive | PDA_VTREF | 0..3.18 |  | ok |
| J10 | 2 | 2 | passive | - | ? |  | nc |
| J10 | 3 | 3 | passive | FPGA_TMS | ? |  | ok |
| J10 | 4 | 4 | passive | GND | 0 |  | ok |
| J10 | 5 | 5 | passive | FPGA_TCK | ? |  | ok |
| J10 | 6 | 6 | passive | GND | 0 |  | ok |
| J10 | 7 | 7 | passive | FPGA_TDO | 0..3.38 |  | ok |
| J10 | 8 | 8 | passive | FPGA_TDI | ? |  | ok |
| J10 | 9 | 9 | passive | BTN_RST_N | 0..3.38 |  | ok |
| J10 | 10 | 10 | passive | GND | 0 |  | ok |
| J10 | 11 | 11 | passive | PDA_CH4 | 0..3.38 |  | ok |
| J10 | 12 | 12 | passive | PDA_CH5 | 0..3.38 |  | ok |
| J10 | 13 | 13 | passive | PDA_CH6 | 0..3.38 |  | ok |
| J10 | 14 | 14 | passive | PDA_CH7 | 0..3.38 |  | ok |
| J10 | 15 | 15 | passive | PDA_CH8 | 0..3.38 |  | ok |
| J10 | 16 | 16 | passive | PDA_CH9 | 0..3.38 |  | ok |
| J10 | 17 | 17 | passive | - | ? |  | nc |
| J10 | 18 | 18 | passive | GND | 0 |  | ok |
| J10 | 19 | 19 | passive | - | ? |  | nc |
| J10 | 20 | 20 | passive | - | ? |  | nc |
| J10 | 21 | 21 | passive | GND | 0 |  | ok |
| J10 | 22 | 22 | passive | GND | 0 |  | ok |
| J10 | 23 | 23 | passive | PDA_VAUX | 3..16 |  | ok |
| J10 | 24 | 24 | passive | PDA_VAUX | 3..16 |  | ok |
| J11 | 1 | 1 | passive | CAM_Y0 | 0..3.38 |  | ok |
| J11 | 2 | 2 | passive | CAM_Y1 | 0..3.38 |  | ok |
| J11 | 3 | 3 | passive | CAM_Y4 | 0..3.38 |  | ok |
| J11 | 4 | 4 | passive | CAM_Y3 | 0..3.38 |  | ok |
| J11 | 5 | 5 | passive | CAM_Y5 | 0..3.38 |  | ok |
| J11 | 6 | 6 | passive | CAM_Y2 | 0..3.38 |  | ok |
| J11 | 7 | 7 | passive | CAM_Y6 | 0..3.38 |  | ok |
| J11 | 8 | 8 | passive | CAM_PCLK | 0..3.38 |  | ok |
| J11 | 9 | 9 | passive | CAM_Y7 | 0..3.38 |  | ok |
| J11 | 10 | 10 | passive | GND | 0 |  | ok |
| J11 | 11 | 11 | passive | CAM_Y8 | 0..3.38 |  | ok |
| J11 | 12 | 12 | passive | CAM_XCLK | 0..3.38 |  | ok |
| J11 | 13 | 13 | passive | CAM_Y9 | 0..3.38 |  | ok |
| J11 | 14 | 14 | passive | CAM_2V8 | 2.74..2.86 |  | ok |
| J11 | 15 | 15 | passive | CAM_DVDD | 1.46..1.54 |  | ok |
| J11 | 16 | 16 | passive | CAM_HREF | 0..3.38 |  | ok |
| J11 | 17 | 17 | passive | CAM_PWDN | 0..3.38 |  | ok |
| J11 | 18 | 18 | passive | CAM_VSYNC | 0..3.38 |  | ok |
| J11 | 19 | 19 | passive | CAM_RESET | 0..3.38 |  | ok |
| J11 | 20 | 20 | passive | CAM_SIOC | 0..3.38 |  | ok |
| J11 | 21 | 21 | passive | CAM_AVDD | 2.74..2.86 |  | ok |
| J11 | 22 | 22 | passive | CAM_SIOD | 0..3.38 |  | ok |
| J11 | 23 | 23 | passive | GND | 0 |  | ok |
| J11 | 24 | 24 | passive | - | ? |  | nc |
| J11 | MP1 | MP | passive | GND | 0 |  | ok |
| J11 | MP2 | MP | passive | GND | 0 |  | ok |
| L31 | 1 | 1 | passive | T1_CN | ? |  | ok |
| L31 | 2 | 2 | passive | T1_N | 0 |  | ok |
| L31 | 3 | 3 | passive | T1_P | 0 |  | ok |
| L31 | 4 | 4 | passive | T1_CP | ? |  | ok |
| Q1 | 1 | S | passive | VIN_F | 8.95..24 |  | ok |
| Q1 | 2 | S | passive | VIN_F | 8.95..24 |  | ok |
| Q1 | 3 | S | passive | VIN_F | 8.95..24 |  | ok |
| Q1 | 4 | G | passive | IDEAL_GATE | ? |  | ok |
| Q1 | 5 | D | passive | VIN_12 | 8.85..24 |  | ok |
| Q1 | 6 | D | passive | VIN_12 | 8.85..24 |  | ok |
| Q1 | 7 | D | passive | VIN_12 | 8.85..24 |  | ok |
| Q1 | 8 | D | passive | VIN_12 | 8.85..24 |  | ok |
| TP1 | 1 | 1 | bus | BUCK5_PGOOD | 4.92..5.12 |  | ok |
| TP2 | 1 | 1 | bus | BUCK33_PGOOD | 3.25..3.38 |  | ok |
| TP3 | 1 | 1 | bus | R1_OSC_CLKOUT | 0..3.38 |  | ok |
| TP5 | 1 | 1 | bus | R2_OSC_CLKOUT | 0..3.38 |  | ok |
| TP7 | 1 | 1 | bus | R3_OSC_CLKOUT | 0..3.38 |  | ok |
| TP9 | 1 | 1 | bus | R4_OSC_CLKOUT | 0..3.38 |  | ok |
| TP11 | 1 | 1 | bus | 1V35_PG | ? |  | ok |
| TP12 | 1 | 1 | bus | 2V5_PG | ? |  | ok |
| U1 | 1 | VCAP | passive | IDEAL_VCAP | ? |  | ok |
| U1 | 2 | GND | ground | GND | 0 |  | ok |
| U1 | 3 | EN | input | VIN_F | 8.95..24 | max 60 abs 65 | ok |
| U1 | 4 | CATHODE | passive | VIN_12 | 8.85..24 |  | ok |
| U1 | 5 | GATE | passive | IDEAL_GATE | ? |  | ok |
| U1 | 6 | ANODE | supply | VIN_F | 8.95..24 | min 4 max 60 abs 65 | ok |
| U2 | 1 | BIAS | supply | 5V_RF | 4.92..5.12 | max 12 abs 16 | ok |
| U2 | 2 | VCC | passive | BUCK5_VCC | ? |  | ok |
| U2 | 3 | AGND | ground | GND | 0 |  | ok |
| U2 | 4 | FB | analog | BUCK5_FB | 0..5.12 | abs 16 | ok |
| U2 | 5 | PGOOD | output | BUCK5_PGOOD | 4.92..5.12 |  | ok |
| U2 | 6 | RT | passive | BUCK5_RT | 0 |  | ok |
| U2 | 7 | EN/SYNC | input | BUCK5_EN | 0..24 | max 36 abs 42 | ok |
| U2 | 8 | VIN1 | supply | VIN_12 | 8.85..24 | min 3 max 36 abs 42 | ok |
| U2 | 9 | PGND1 | ground | GND | 0 |  | ok |
| U2 | 10 | SW | passive | BUCK5_SW | 4.92..5.12 |  | ok |
| U2 | 11 | PGND2 | ground | GND | 0 |  | ok |
| U2 | 12 | VIN2 | supply | VIN_12 | 8.85..24 | min 3 max 36 abs 42 | ok |
| U2 | 13 | RBOOT | passive | BUCK5_RBOOT | ? |  | ok |
| U2 | 14 | CBOOT | passive | BUCK5_CBOOT | ? |  | ok |
| U3 | 1 | BIAS | supply | 3V3 | 3.25..3.38 | max 12 abs 16 | ok |
| U3 | 2 | VCC | passive | BUCK33_VCC | ? |  | ok |
| U3 | 3 | AGND | ground | GND | 0 |  | ok |
| U3 | 4 | FB | analog | BUCK33_FB | 0..3.38 | abs 16 | ok |
| U3 | 5 | PGOOD | output | BUCK33_PGOOD | 3.25..3.38 |  | ok |
| U3 | 6 | RT | passive | BUCK33_RT | 0 |  | ok |
| U3 | 7 | EN/SYNC | input | BUCK5_PGOOD | 4.92..5.12 | max 36 abs 42 | ok |
| U3 | 8 | VIN1 | supply | VIN_12 | 8.85..24 | min 3 max 36 abs 42 | ok |
| U3 | 9 | PGND1 | ground | GND | 0 |  | ok |
| U3 | 10 | SW | passive | BUCK33_SW | 3.25..3.38 |  | ok |
| U3 | 11 | PGND2 | ground | GND | 0 |  | ok |
| U3 | 12 | VIN2 | supply | VIN_12 | 8.85..24 | min 3 max 36 abs 42 | ok |
| U3 | 13 | RBOOT | passive | BUCK33_RBOOT | ? |  | ok |
| U3 | 14 | CBOOT | passive | BUCK33_CBOOT | ? |  | ok |
| U4 | 1 | IN | supply | 3V3 | 3.25..3.38 | min 2.2 max 5.5 abs 6 | ok |
| U4 | 2 | GND | ground | GND | 0 |  | ok |
| U4 | 3 | EN | input | 3V3 | 3.25..3.38 | min 0 max 5.5 abs 6 | ok |
| U4 | 4 | N/C | nc | - | ? |  | nc |
| U4 | 5 | OUT | supply_out | OSC_1V8 | 1.76..1.84 |  | ok |
| U5 | 1 | IN | supply | 3V3 | 3.25..3.38 | min 2.2 max 5.5 abs 6 | ok |
| U5 | 2 | GND | ground | GND | 0 |  | ok |
| U5 | 3 | EN | input | 3V3 | 3.25..3.38 | min 0 max 5.5 abs 6 | ok |
| U5 | 4 | N/C | nc | - | ? |  | nc |
| U5 | 5 | OUT | supply_out | CLKBUF_1V8 | 1.76..1.84 |  | ok |
| U6 | 1 | CLKIN | input | CLK40_IN | 0..1.84 | abs 3.6 | ok |
| U6 | 2 | 1G | input | CLKBUF_OE | 1.76..1.84 | abs 3.6 | ok |
| U6 | 3 | Y0 | output | CLK40_2_BUF | 0..1.84 |  | ok |
| U6 | 4 | GND | ground | GND | 0 |  | ok |
| U6 | 5 | VDD | supply | CLKBUF_1V8 | 1.76..1.84 | min 1.71 max 3.46 abs 3.6 | ok |
| U6 | 6 | Y4 | output | CLK40_F_SRC | 0..1.84 |  | ok |
| U6 | 7 | GND | ground | GND | 0 |  | ok |
| U6 | 8 | VDD | supply | CLKBUF_1V8 | 1.76..1.84 | min 1.71 max 3.46 abs 3.6 | ok |
| U6 | 9 | Y5 | output | - | ? |  | nc |
| U6 | 10 | GND | ground | GND | 0 |  | ok |
| U6 | 11 | Y2 | output | CLK40_1_BUF | 0..1.84 |  | ok |
| U6 | 12 | VDD | supply | CLKBUF_1V8 | 1.76..1.84 | min 1.71 max 3.46 abs 3.6 | ok |
| U6 | 13 | Y3 | output | CLK40_3_BUF | 0..1.84 |  | ok |
| U6 | 14 | Y1 | output | CLK40_4_BUF | 0..1.84 |  | ok |
| U7 | 1 | NC | nc | - | ? |  | nc |
| U7 | 2 | A | input | CLK40_FPGA_1V8 | 0..1.84 | min 0 max 5.5 abs 7 | ok |
| U7 | 3 | GND | ground | GND | 0 |  | ok |
| U7 | 4 | Y | output | CLK40_FPGA | 0..3.38 |  | ok |
| U7 | 5 | VCC | supply | 3V3 | 3.25..3.38 | min 1.6 max 5.5 abs 7 | ok |
| U8 | A1 | VSS | ground | GND | 0 |  | ok |
| U8 | A2 | VSS | ground | GND | 0 |  | ok |
| U8 | A3 | GPIO_42 (DP11) | output | - | ? |  | nc |
| U8 | A4 | GPIO_44 (DP13) | output | - | ? |  | nc |
| U8 | A5 | VIN_SRAM | supply | R1_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U8 | A6 | VSSA | ground | GND | 0 |  | ok |
| U8 | A7 | CLKP | input | R1_CLK40 | 0..1.84 | max 1.95 abs 2 | ok |
| U8 | A8 | VSSA | ground | GND | 0 |  | ok |
| U8 | A9 | VOUT_14SYNTH | passive | R1_VOUT14_SYNTH | ? |  | ok |
| U8 | A10 | VOUT_14APLL | passive | R1_VOUT14_APLL | ? |  | ok |
| U8 | A11 | VSSA | ground | GND | 0 |  | ok |
| U8 | A12 | VIN_18VCO | supply | R1_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U8 | A13 | VSSA | ground | GND | 0 |  | ok |
| U8 | A14 | OSC_CLKOUT | output | R1_OSC_CLKOUT | 0..3.38 |  | ok |
| U8 | A15 | VSSA | ground | GND | 0 |  | ok |
| U8 | A16 | VBGAP | passive | R1_VBGAP | ? |  | ok |
| U8 | A17 | VSSA | ground | GND | 0 |  | ok |
| U8 | A18 | VSSA | ground | GND | 0 |  | ok |
| U8 | B1 | VIOIN_18 | supply | R1_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U8 | B2 | SPI_HOST_INTR | io | - | ? |  | nc |
| U8 | B3 | GPIO_40 (DP9) | output | - | ? |  | nc |
| U8 | B4 | GPIO_43 (DP12) | output | - | ? |  | nc |
| U8 | B5 | GPIO_46 (DP15) | output | - | ? |  | nc |
| U8 | B6 | VSSA | ground | GND | 0 |  | ok |
| U8 | B7 | CLKM | input | GND | 0 | max 1.95 abs 2 | ok |
| U8 | B8 | VSSA | ground | GND | 0 |  | ok |
| U8 | B9 | VSSA | ground | GND | 0 |  | ok |
| U8 | B10 | VSSA | ground | GND | 0 |  | ok |
| U8 | B11 | VSSA | ground | GND | 0 |  | ok |
| U8 | B12 | VSSA | ground | GND | 0 |  | ok |
| U8 | B13 | VSSA | ground | GND | 0 |  | ok |
| U8 | B14 | VSSA | ground | GND | 0 |  | ok |
| U8 | B15 | VSSA | ground | GND | 0 |  | ok |
| U8 | B16 | VSSA | ground | GND | 0 |  | ok |
| U8 | B17 | VSSA | ground | GND | 0 |  | ok |
| U8 | B18 | VSSA | ground | GND | 0 |  | ok |
| U8 | C1 | VNWA | supply | R1_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U8 | C2 | SPIA_CS_N | io | - | ? |  | nc |
| U8 | C3 | GPIO_39 (DP8) | output | - | ? |  | nc |
| U8 | C4 | GPIO_41 (DP10) | output | - | ? |  | nc |
| U8 | C5 | GPIO_45 (DP14) | output | - | ? |  | nc |
| U8 | C6 | VSSA | ground | GND | 0 |  | ok |
| U8 | C7 | VSSA | ground | GND | 0 |  | ok |
| U8 | C8 | VSSA | ground | GND | 0 |  | ok |
| U8 | C9 | ANAMUX / GPADC5 | analog | - | ? |  | nc |
| U8 | C10 | VSENSE / GPADC6 | analog | - | ? |  | nc |
| U8 | C11 | VIN_18VCO | supply | R1_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U8 | C12 | VSSA | ground | GND | 0 |  | ok |
| U8 | C13 | VSSA | ground | GND | 0 |  | ok |
| U8 | C14 | VSSA | ground | GND | 0 |  | ok |
| U8 | C15 | VIN_18CLK | supply | R1_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U8 | C16 | VSSA | ground | GND | 0 |  | ok |
| U8 | C17 | VSSA | ground | GND | 0 |  | ok |
| U8 | C18 | VIN_18CLK | supply | R1_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U8 | D1 | SPIA_MISO | io | - | ? |  | nc |
| U8 | D2 | SPIA_CLK | io | - | ? |  | nc |
| U8 | D3 | SPIB_CS_N | io | - | ? |  | nc |
| U8 | D16 | VSSA | ground | GND | 0 |  | ok |
| U8 | D17 | VSSA | ground | GND | 0 |  | ok |
| U8 | D18 | VSSA | ground | GND | 0 |  | ok |
| U8 | E1 | VDDIN | supply | R1_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U8 | E2 | SPIB_CLK | io | R1_LOGGER | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | E3 | VSS | ground | GND | 0 |  | ok |
| U8 | E16 | VSSA | ground | GND | 0 |  | ok |
| U8 | E17 | VSSA | ground | GND | 0 |  | ok |
| U8 | E18 | VSSA | ground | GND | 0 |  | ok |
| U8 | F1 | VIOIN_18 | supply | R1_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U8 | F2 | SPIA_MOSI | io | - | ? |  | nc |
| U8 | F3 | VSS | ground | GND | 0 |  | ok |
| U8 | F16 | VSSA | ground | GND | 0 |  | ok |
| U8 | F17 | VSSA | ground | GND | 0 |  | ok |
| U8 | F18 | VSSA | ground | GND | 0 |  | ok |
| U8 | G1 | SPIB_MOSI | io | - | ? |  | nc |
| U8 | G2 | QSPI[1] | io | R1_QSPI_D1_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | G3 | SPIB_MISO | io | - | ? |  | nc |
| U8 | G16 | VOUT_PA | supply | R1_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U8 | G17 | VOUT_PA | supply | R1_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U8 | G18 | VOUT_PA | supply | R1_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U8 | H1 | VIOIN | supply | R1_VIO | 3.25..3.38 | min 3.13 max 3.45 abs 3.8 | ok |
| U8 | H2 | QSPI_CLK | io | R1_QSPI_CLK_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | H3 | QSPI[0] | io | R1_QSPI_D0_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | H16 | VIN_13RF2 | supply | R1_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U8 | H17 | VIN_13RF2 | supply | R1_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U8 | H18 | VIN_13RF2 | supply | R1_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U8 | J1 | VDDIN | supply | R1_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U8 | J2 | QSPI_CS_N | io | R1_QSPI_CS_N | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | J3 | QSPI[2] | io | R1_QSPI_D2_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | J16 | VIN_13RF1 | supply | R1_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U8 | J17 | VIN_13RF1 | supply | R1_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U8 | J18 | VIN_13RF1 | supply | R1_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U8 | K1 | VIOIN_18 | supply | R1_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U8 | K2 | QSPI[3] | io | R1_QSPI_D3_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | K3 | GPIO_2 | io | R1_FRAME_START | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | K16 | VSSA | ground | GND | 0 |  | ok |
| U8 | K17 | VSSA | ground | GND | 0 |  | ok |
| U8 | K18 | VSSA | ground | GND | 0 |  | ok |
| U8 | L1 | GPIO_38 (DP7) | output | - | ? |  | nc |
| U8 | L2 | GPIO_37 (DP6) | output | - | ? |  | nc |
| U8 | L3 | GPIO_1 | io | - | ? |  | nc |
| U8 | L16 | VSSA | ground | GND | 0 |  | ok |
| U8 | L17 | VSSA | ground | GND | 0 |  | ok |
| U8 | L18 | VSSA | ground | GND | 0 |  | ok |
| U8 | M1 | GPIO_36 (DP5) | output | - | ? |  | nc |
| U8 | M2 | GPIO_0 | io | - | ? |  | nc |
| U8 | M3 | SYNC_OUT | io | R1_SOP1_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | M16 | VIN_18BB | supply | R1_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U8 | M17 | VIN_18BB | supply | R1_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U8 | M18 | VIN_18BB | supply | R1_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U8 | N1 | LVDS_TXM[0] | bus | R1_LVDS_D0_N | 0..2.55 |  | ok |
| U8 | N2 | LVDS_TXP[0] | bus | R1_LVDS_D0_P | 0..2.55 |  | ok |
| U8 | N3 | VSS | ground | GND | 0 |  | ok |
| U8 | N16 | VSSA | ground | GND | 0 |  | ok |
| U8 | N17 | VSSA | ground | GND | 0 |  | ok |
| U8 | N18 | VSSA | ground | GND | 0 |  | ok |
| U8 | P1 | LVDS_TXM[1] | bus | R1_LVDS_D1_N | 0..2.55 |  | ok |
| U8 | P2 | LVDS_TXP[1] | bus | R1_LVDS_D1_P | 0..2.55 |  | ok |
| U8 | P3 | VSS | ground | GND | 0 |  | ok |
| U8 | P16 | VSSA | ground | GND | 0 |  | ok |
| U8 | P17 | Analog Test2 / GPADC2 | analog | - | ? |  | nc |
| U8 | P18 | Analog Test1 / GPADC1 | analog | - | ? |  | nc |
| U8 | R1 | LVDS_CLKP | bus | R1_LVDS_CLK_P | 0..2.55 |  | ok |
| U8 | R2 | LVDS_CLKM | bus | R1_LVDS_CLK_N | 0..2.55 |  | ok |
| U8 | R3 | VSS | ground | GND | 0 |  | ok |
| U8 | R16 | VSSA | ground | GND | 0 |  | ok |
| U8 | R17 | VSSA | ground | GND | 0 |  | ok |
| U8 | R18 | Analog Test3 / GPADC3 | analog | - | ? |  | nc |
| U8 | T1 | LVDS_FRCLKP | bus | R1_LVDS_FRCLK_P | 0..2.55 |  | ok |
| U8 | T2 | LVDS_FRCLKM | bus | R1_LVDS_FRCLK_N | 0..2.55 |  | ok |
| U8 | T3 | TCK | input | R1_TCK | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | T4 | VSS | ground | GND | 0 |  | ok |
| U8 | T5 | VSS | ground | GND | 0 |  | ok |
| U8 | T6 | VSS | ground | GND | 0 |  | ok |
| U8 | T7 | VSS | ground | GND | 0 |  | ok |
| U8 | T8 | VSS | ground | GND | 0 |  | ok |
| U8 | T9 | VSS | ground | GND | 0 |  | ok |
| U8 | T10 | VSS | ground | GND | 0 |  | ok |
| U8 | T11 | VSS | ground | GND | 0 |  | ok |
| U8 | T12 | VSS | ground | GND | 0 |  | ok |
| U8 | T13 | VSS | ground | GND | 0 |  | ok |
| U8 | T14 | VSS | ground | GND | 0 |  | ok |
| U8 | T15 | VSS | ground | GND | 0 |  | ok |
| U8 | T16 | VSS | ground | GND | 0 |  | ok |
| U8 | T17 | VSSA | ground | GND | 0 |  | ok |
| U8 | T18 | Analog Test4 / GPADC4 | analog | - | ? |  | nc |
| U8 | U1 | VSS | ground | GND | 0 |  | ok |
| U8 | U2 | VIOIN_18DIFF | supply | R1_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U8 | U3 | GPIO_47 (DMM_CLK) | output | - | ? |  | nc |
| U8 | U4 | DMM_SYNC | output | - | ? |  | nc |
| U8 | U5 | GPIO_34 (DP3) | output | - | ? |  | nc |
| U8 | U6 | GPIO_32 (DP1) | output | - | ? |  | nc |
| U8 | U7 | GPIO_31 (DP0) | output | - | ? |  | nc |
| U8 | U8 | TMS | input | R1_TMS | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | U9 | TDI | input | R1_TDI | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | U10 | TDO | io | R1_SOP0_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | U11 | NRESET | input | R1_NRESET | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | U12 | SYNC_IN | io | R1_SYNC_IN | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | U13 | WARM_RESET | io | R1_WARM_RESET | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | U14 | NERROR_IN | input | R1_NERROR_IN | 3.25..3.38 | max 3.25 abs 3.55 | ok |
| U8 | U15 | NERROR_OUT | output | R1_NERROR_OUT | 0..3.38 |  | ok |
| U8 | U16 | RS232_TX | output | R1_UART_TX | 0..3.38 |  | ok |
| U8 | U17 | VSSA | ground | GND | 0 |  | ok |
| U8 | U18 | VSSA | ground | GND | 0 |  | ok |
| U8 | V1 | VSS | ground | GND | 0 |  | ok |
| U8 | V2 | VPP | nc | - | ? |  | nc |
| U8 | V3 | GPIO_35 (DP4) | output | - | ? |  | nc |
| U8 | V4 | VDDIN | supply | R1_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U8 | V5 | GPIO_33 (DP2) | output | - | ? |  | nc |
| U8 | V6 | VIN_SRAM | supply | R1_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U8 | V7 | VNWA | supply | R1_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U8 | V8 | VDDIN | supply | R1_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U8 | V9 | VIOIN | supply | R1_VIO | 3.25..3.38 | min 3.13 max 3.45 abs 3.8 | ok |
| U8 | V10 | PMIC_CLKOUT | io | R1_SOP2_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | V11 | VIOIN_18 | supply | R1_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U8 | V12 | VIN_SRAM | supply | R1_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U8 | V13 | MCU_CLKOUT | io | - | ? |  | nc |
| U8 | V14 | VNWA | supply | R1_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U8 | V15 | VDDIN | supply | R1_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U8 | V16 | RS232_RX | input | R1_RS232_RX | 0..3.38 | max 3.25 abs 3.55 | ok |
| U8 | V17 | VSSA | ground | GND | 0 |  | ok |
| U8 | V18 | VSSA | ground | GND | 0 |  | ok |
| U9 | 1 | MODE/SYNC | input | R1_1V0_MODE | 4.92..5.12 | max 6 abs 6.5 | ok |
| U9 | 2 | VIN | supply | 5V_RF | 4.92..5.12 | min 2.75 max 6 abs 6.5 | ok |
| U9 | 3 | SW | passive | R1_1V0_SW | 0.998..1.04 |  | ok |
| U9 | 4 | GND | ground | GND | 0 |  | ok |
| U9 | 5 | FB | analog | R1_1V0_FB | 0..1.04 | abs 4 | ok |
| U9 | 6 | SS/TR | passive | R1_1V0_SS | ? |  | ok |
| U9 | 7 | COMP/FSET | passive | R1_1V0_FSET | 0 |  | ok |
| U9 | 8 | EN | input | BUCK33_PGOOD | 3.25..3.38 | max 6 abs 6.5 | ok |
| U9 | 9 | PG | output | R1_NRESET | 0..3.38 |  | ok |
| U10 | 1 | VIN | supply | 5V_RF | 4.92..5.12 | min 2.7 max 6 abs 6.5 | ok |
| U10 | 2 | EN | input | BUCK33_PGOOD | 3.25..3.38 | max 6 abs 6.5 | ok |
| U10 | 3 | MODE/SYNC | input | R1_1V2_MODE | 4.92..5.12 | max 6 abs 6.5 | ok |
| U10 | 4 | COMP/FSET | passive | R1_1V2_FSET | 0 |  | ok |
| U10 | 5 | FB | analog | R1_1V2_FB | 0..1.29 | abs 6.5 | ok |
| U10 | 6 | PG | output | R1_NRESET | 0..3.38 |  | ok |
| U10 | 7 | SW | passive | R1_1V2_SW | 1.24..1.29 |  | ok |
| U10 | 8 | GND | ground | GND | 0 |  | ok |
| U11 | 1 | VIN | supply | 5V_RF | 4.92..5.12 | min 2.7 max 6 abs 6.5 | ok |
| U11 | 2 | EN | input | BUCK33_PGOOD | 3.25..3.38 | max 6 abs 6.5 | ok |
| U11 | 3 | MODE/SYNC | input | R1_1V8_MODE | 4.92..5.12 | max 6 abs 6.5 | ok |
| U11 | 4 | COMP/FSET | passive | R1_1V8_FSET | 0 |  | ok |
| U11 | 5 | FB | analog | R1_1V8_FB | 0..1.87 | abs 6.5 | ok |
| U11 | 6 | PG | output | R1_NRESET | 0..3.38 |  | ok |
| U11 | 7 | SW | passive | R1_1V8_SW | 1.8..1.87 |  | ok |
| U11 | 8 | GND | ground | GND | 0 |  | ok |
| U12 | 1 | CS# | input | R1_QSPI_CS_N | 0..3.38 | max 3.75 abs 3.75 | ok |
| U12 | 2 | SO/SIO1 | io | R1_QSPI_D1 | 0..3.38 |  | ok |
| U12 | 3 | WP#/SIO2 | io | R1_QSPI_D2 | 0..3.38 |  | ok |
| U12 | 4 | GND | ground | GND | 0 |  | ok |
| U12 | 5 | SI/SIO0 | io | R1_QSPI_D0 | 0..3.38 |  | ok |
| U12 | 6 | SCLK | input | R1_QSPI_CLK | 0..3.38 |  | ok |
| U12 | 7 | RESET#/SIO3 | io | R1_QSPI_D3 | 0..3.38 |  | ok |
| U12 | 8 | VCC | supply | R1_VIO | 3.25..3.38 | min 1.65 max 3.6 abs 4 | ok |
| U12 | 9 | EP | ground | GND | 0 |  | ok |
| U13 | A1 | VSS | ground | GND | 0 |  | ok |
| U13 | A2 | VSS | ground | GND | 0 |  | ok |
| U13 | A3 | GPIO_42 (DP11) | output | - | ? |  | nc |
| U13 | A4 | GPIO_44 (DP13) | output | - | ? |  | nc |
| U13 | A5 | VIN_SRAM | supply | R2_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U13 | A6 | VSSA | ground | GND | 0 |  | ok |
| U13 | A7 | CLKP | input | R2_CLK40 | 0..1.84 | max 1.95 abs 2 | ok |
| U13 | A8 | VSSA | ground | GND | 0 |  | ok |
| U13 | A9 | VOUT_14SYNTH | passive | R2_VOUT14_SYNTH | ? |  | ok |
| U13 | A10 | VOUT_14APLL | passive | R2_VOUT14_APLL | ? |  | ok |
| U13 | A11 | VSSA | ground | GND | 0 |  | ok |
| U13 | A12 | VIN_18VCO | supply | R2_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U13 | A13 | VSSA | ground | GND | 0 |  | ok |
| U13 | A14 | OSC_CLKOUT | output | R2_OSC_CLKOUT | 0..3.38 |  | ok |
| U13 | A15 | VSSA | ground | GND | 0 |  | ok |
| U13 | A16 | VBGAP | passive | R2_VBGAP | ? |  | ok |
| U13 | A17 | VSSA | ground | GND | 0 |  | ok |
| U13 | A18 | VSSA | ground | GND | 0 |  | ok |
| U13 | B1 | VIOIN_18 | supply | R2_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U13 | B2 | SPI_HOST_INTR | io | - | ? |  | nc |
| U13 | B3 | GPIO_40 (DP9) | output | - | ? |  | nc |
| U13 | B4 | GPIO_43 (DP12) | output | - | ? |  | nc |
| U13 | B5 | GPIO_46 (DP15) | output | - | ? |  | nc |
| U13 | B6 | VSSA | ground | GND | 0 |  | ok |
| U13 | B7 | CLKM | input | GND | 0 | max 1.95 abs 2 | ok |
| U13 | B8 | VSSA | ground | GND | 0 |  | ok |
| U13 | B9 | VSSA | ground | GND | 0 |  | ok |
| U13 | B10 | VSSA | ground | GND | 0 |  | ok |
| U13 | B11 | VSSA | ground | GND | 0 |  | ok |
| U13 | B12 | VSSA | ground | GND | 0 |  | ok |
| U13 | B13 | VSSA | ground | GND | 0 |  | ok |
| U13 | B14 | VSSA | ground | GND | 0 |  | ok |
| U13 | B15 | VSSA | ground | GND | 0 |  | ok |
| U13 | B16 | VSSA | ground | GND | 0 |  | ok |
| U13 | B17 | VSSA | ground | GND | 0 |  | ok |
| U13 | B18 | VSSA | ground | GND | 0 |  | ok |
| U13 | C1 | VNWA | supply | R2_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U13 | C2 | SPIA_CS_N | io | - | ? |  | nc |
| U13 | C3 | GPIO_39 (DP8) | output | - | ? |  | nc |
| U13 | C4 | GPIO_41 (DP10) | output | - | ? |  | nc |
| U13 | C5 | GPIO_45 (DP14) | output | - | ? |  | nc |
| U13 | C6 | VSSA | ground | GND | 0 |  | ok |
| U13 | C7 | VSSA | ground | GND | 0 |  | ok |
| U13 | C8 | VSSA | ground | GND | 0 |  | ok |
| U13 | C9 | ANAMUX / GPADC5 | analog | - | ? |  | nc |
| U13 | C10 | VSENSE / GPADC6 | analog | - | ? |  | nc |
| U13 | C11 | VIN_18VCO | supply | R2_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U13 | C12 | VSSA | ground | GND | 0 |  | ok |
| U13 | C13 | VSSA | ground | GND | 0 |  | ok |
| U13 | C14 | VSSA | ground | GND | 0 |  | ok |
| U13 | C15 | VIN_18CLK | supply | R2_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U13 | C16 | VSSA | ground | GND | 0 |  | ok |
| U13 | C17 | VSSA | ground | GND | 0 |  | ok |
| U13 | C18 | VIN_18CLK | supply | R2_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U13 | D1 | SPIA_MISO | io | - | ? |  | nc |
| U13 | D2 | SPIA_CLK | io | - | ? |  | nc |
| U13 | D3 | SPIB_CS_N | io | - | ? |  | nc |
| U13 | D16 | VSSA | ground | GND | 0 |  | ok |
| U13 | D17 | VSSA | ground | GND | 0 |  | ok |
| U13 | D18 | VSSA | ground | GND | 0 |  | ok |
| U13 | E1 | VDDIN | supply | R2_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U13 | E2 | SPIB_CLK | io | R2_LOGGER | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | E3 | VSS | ground | GND | 0 |  | ok |
| U13 | E16 | VSSA | ground | GND | 0 |  | ok |
| U13 | E17 | VSSA | ground | GND | 0 |  | ok |
| U13 | E18 | VSSA | ground | GND | 0 |  | ok |
| U13 | F1 | VIOIN_18 | supply | R2_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U13 | F2 | SPIA_MOSI | io | - | ? |  | nc |
| U13 | F3 | VSS | ground | GND | 0 |  | ok |
| U13 | F16 | VSSA | ground | GND | 0 |  | ok |
| U13 | F17 | VSSA | ground | GND | 0 |  | ok |
| U13 | F18 | VSSA | ground | GND | 0 |  | ok |
| U13 | G1 | SPIB_MOSI | io | - | ? |  | nc |
| U13 | G2 | QSPI[1] | io | R2_QSPI_D1_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | G3 | SPIB_MISO | io | - | ? |  | nc |
| U13 | G16 | VOUT_PA | supply | R2_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U13 | G17 | VOUT_PA | supply | R2_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U13 | G18 | VOUT_PA | supply | R2_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U13 | H1 | VIOIN | supply | R2_VIO | 3.25..3.38 | min 3.13 max 3.45 abs 3.8 | ok |
| U13 | H2 | QSPI_CLK | io | R2_QSPI_CLK_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | H3 | QSPI[0] | io | R2_QSPI_D0_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | H16 | VIN_13RF2 | supply | R2_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U13 | H17 | VIN_13RF2 | supply | R2_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U13 | H18 | VIN_13RF2 | supply | R2_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U13 | J1 | VDDIN | supply | R2_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U13 | J2 | QSPI_CS_N | io | R2_QSPI_CS_N | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | J3 | QSPI[2] | io | R2_QSPI_D2_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | J16 | VIN_13RF1 | supply | R2_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U13 | J17 | VIN_13RF1 | supply | R2_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U13 | J18 | VIN_13RF1 | supply | R2_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U13 | K1 | VIOIN_18 | supply | R2_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U13 | K2 | QSPI[3] | io | R2_QSPI_D3_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | K3 | GPIO_2 | io | R2_FRAME_START | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | K16 | VSSA | ground | GND | 0 |  | ok |
| U13 | K17 | VSSA | ground | GND | 0 |  | ok |
| U13 | K18 | VSSA | ground | GND | 0 |  | ok |
| U13 | L1 | GPIO_38 (DP7) | output | - | ? |  | nc |
| U13 | L2 | GPIO_37 (DP6) | output | - | ? |  | nc |
| U13 | L3 | GPIO_1 | io | - | ? |  | nc |
| U13 | L16 | VSSA | ground | GND | 0 |  | ok |
| U13 | L17 | VSSA | ground | GND | 0 |  | ok |
| U13 | L18 | VSSA | ground | GND | 0 |  | ok |
| U13 | M1 | GPIO_36 (DP5) | output | - | ? |  | nc |
| U13 | M2 | GPIO_0 | io | - | ? |  | nc |
| U13 | M3 | SYNC_OUT | io | R2_SOP1_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | M16 | VIN_18BB | supply | R2_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U13 | M17 | VIN_18BB | supply | R2_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U13 | M18 | VIN_18BB | supply | R2_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U13 | N1 | LVDS_TXM[0] | bus | R2_LVDS_D0_N | 0..2.55 |  | ok |
| U13 | N2 | LVDS_TXP[0] | bus | R2_LVDS_D0_P | 0..2.55 |  | ok |
| U13 | N3 | VSS | ground | GND | 0 |  | ok |
| U13 | N16 | VSSA | ground | GND | 0 |  | ok |
| U13 | N17 | VSSA | ground | GND | 0 |  | ok |
| U13 | N18 | VSSA | ground | GND | 0 |  | ok |
| U13 | P1 | LVDS_TXM[1] | bus | R2_LVDS_D1_N | 0..2.55 |  | ok |
| U13 | P2 | LVDS_TXP[1] | bus | R2_LVDS_D1_P | 0..2.55 |  | ok |
| U13 | P3 | VSS | ground | GND | 0 |  | ok |
| U13 | P16 | VSSA | ground | GND | 0 |  | ok |
| U13 | P17 | Analog Test2 / GPADC2 | analog | - | ? |  | nc |
| U13 | P18 | Analog Test1 / GPADC1 | analog | - | ? |  | nc |
| U13 | R1 | LVDS_CLKP | bus | R2_LVDS_CLK_P | 0..2.55 |  | ok |
| U13 | R2 | LVDS_CLKM | bus | R2_LVDS_CLK_N | 0..2.55 |  | ok |
| U13 | R3 | VSS | ground | GND | 0 |  | ok |
| U13 | R16 | VSSA | ground | GND | 0 |  | ok |
| U13 | R17 | VSSA | ground | GND | 0 |  | ok |
| U13 | R18 | Analog Test3 / GPADC3 | analog | - | ? |  | nc |
| U13 | T1 | LVDS_FRCLKP | bus | R2_LVDS_FRCLK_P | 0..2.55 |  | ok |
| U13 | T2 | LVDS_FRCLKM | bus | R2_LVDS_FRCLK_N | 0..2.55 |  | ok |
| U13 | T3 | TCK | input | R2_TCK | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | T4 | VSS | ground | GND | 0 |  | ok |
| U13 | T5 | VSS | ground | GND | 0 |  | ok |
| U13 | T6 | VSS | ground | GND | 0 |  | ok |
| U13 | T7 | VSS | ground | GND | 0 |  | ok |
| U13 | T8 | VSS | ground | GND | 0 |  | ok |
| U13 | T9 | VSS | ground | GND | 0 |  | ok |
| U13 | T10 | VSS | ground | GND | 0 |  | ok |
| U13 | T11 | VSS | ground | GND | 0 |  | ok |
| U13 | T12 | VSS | ground | GND | 0 |  | ok |
| U13 | T13 | VSS | ground | GND | 0 |  | ok |
| U13 | T14 | VSS | ground | GND | 0 |  | ok |
| U13 | T15 | VSS | ground | GND | 0 |  | ok |
| U13 | T16 | VSS | ground | GND | 0 |  | ok |
| U13 | T17 | VSSA | ground | GND | 0 |  | ok |
| U13 | T18 | Analog Test4 / GPADC4 | analog | - | ? |  | nc |
| U13 | U1 | VSS | ground | GND | 0 |  | ok |
| U13 | U2 | VIOIN_18DIFF | supply | R2_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U13 | U3 | GPIO_47 (DMM_CLK) | output | - | ? |  | nc |
| U13 | U4 | DMM_SYNC | output | - | ? |  | nc |
| U13 | U5 | GPIO_34 (DP3) | output | - | ? |  | nc |
| U13 | U6 | GPIO_32 (DP1) | output | - | ? |  | nc |
| U13 | U7 | GPIO_31 (DP0) | output | - | ? |  | nc |
| U13 | U8 | TMS | input | R2_TMS | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | U9 | TDI | input | R2_TDI | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | U10 | TDO | io | R2_SOP0_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | U11 | NRESET | input | R2_NRESET | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | U12 | SYNC_IN | io | R2_SYNC_IN | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | U13 | WARM_RESET | io | R2_WARM_RESET | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | U14 | NERROR_IN | input | R2_NERROR_IN | 3.25..3.38 | max 3.25 abs 3.55 | ok |
| U13 | U15 | NERROR_OUT | output | R2_NERROR_OUT | 0..3.38 |  | ok |
| U13 | U16 | RS232_TX | output | R2_UART_TX | 0..3.38 |  | ok |
| U13 | U17 | VSSA | ground | GND | 0 |  | ok |
| U13 | U18 | VSSA | ground | GND | 0 |  | ok |
| U13 | V1 | VSS | ground | GND | 0 |  | ok |
| U13 | V2 | VPP | nc | - | ? |  | nc |
| U13 | V3 | GPIO_35 (DP4) | output | - | ? |  | nc |
| U13 | V4 | VDDIN | supply | R2_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U13 | V5 | GPIO_33 (DP2) | output | - | ? |  | nc |
| U13 | V6 | VIN_SRAM | supply | R2_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U13 | V7 | VNWA | supply | R2_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U13 | V8 | VDDIN | supply | R2_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U13 | V9 | VIOIN | supply | R2_VIO | 3.25..3.38 | min 3.13 max 3.45 abs 3.8 | ok |
| U13 | V10 | PMIC_CLKOUT | io | R2_SOP2_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | V11 | VIOIN_18 | supply | R2_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U13 | V12 | VIN_SRAM | supply | R2_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U13 | V13 | MCU_CLKOUT | io | - | ? |  | nc |
| U13 | V14 | VNWA | supply | R2_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U13 | V15 | VDDIN | supply | R2_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U13 | V16 | RS232_RX | input | R2_RS232_RX | 0..3.38 | max 3.25 abs 3.55 | ok |
| U13 | V17 | VSSA | ground | GND | 0 |  | ok |
| U13 | V18 | VSSA | ground | GND | 0 |  | ok |
| U14 | 1 | MODE/SYNC | input | R2_1V0_MODE | 4.92..5.12 | max 6 abs 6.5 | ok |
| U14 | 2 | VIN | supply | 5V_RF | 4.92..5.12 | min 2.75 max 6 abs 6.5 | ok |
| U14 | 3 | SW | passive | R2_1V0_SW | 0.998..1.04 |  | ok |
| U14 | 4 | GND | ground | GND | 0 |  | ok |
| U14 | 5 | FB | analog | R2_1V0_FB | 0..1.04 | abs 4 | ok |
| U14 | 6 | SS/TR | passive | R2_1V0_SS | ? |  | ok |
| U14 | 7 | COMP/FSET | passive | R2_1V0_FSET | 0 |  | ok |
| U14 | 8 | EN | input | BUCK33_PGOOD | 3.25..3.38 | max 6 abs 6.5 | ok |
| U14 | 9 | PG | output | R2_NRESET | 0..3.38 |  | ok |
| U15 | 1 | VIN | supply | 5V_RF | 4.92..5.12 | min 2.7 max 6 abs 6.5 | ok |
| U15 | 2 | EN | input | BUCK33_PGOOD | 3.25..3.38 | max 6 abs 6.5 | ok |
| U15 | 3 | MODE/SYNC | input | R2_1V2_MODE | 4.92..5.12 | max 6 abs 6.5 | ok |
| U15 | 4 | COMP/FSET | passive | R2_1V2_FSET | 0 |  | ok |
| U15 | 5 | FB | analog | R2_1V2_FB | 0..1.29 | abs 6.5 | ok |
| U15 | 6 | PG | output | R2_NRESET | 0..3.38 |  | ok |
| U15 | 7 | SW | passive | R2_1V2_SW | 1.24..1.29 |  | ok |
| U15 | 8 | GND | ground | GND | 0 |  | ok |
| U16 | 1 | VIN | supply | 5V_RF | 4.92..5.12 | min 2.7 max 6 abs 6.5 | ok |
| U16 | 2 | EN | input | BUCK33_PGOOD | 3.25..3.38 | max 6 abs 6.5 | ok |
| U16 | 3 | MODE/SYNC | input | R2_1V8_MODE | 4.92..5.12 | max 6 abs 6.5 | ok |
| U16 | 4 | COMP/FSET | passive | R2_1V8_FSET | 0 |  | ok |
| U16 | 5 | FB | analog | R2_1V8_FB | 0..1.87 | abs 6.5 | ok |
| U16 | 6 | PG | output | R2_NRESET | 0..3.38 |  | ok |
| U16 | 7 | SW | passive | R2_1V8_SW | 1.8..1.87 |  | ok |
| U16 | 8 | GND | ground | GND | 0 |  | ok |
| U17 | 1 | CS# | input | R2_QSPI_CS_N | 0..3.38 | max 3.75 abs 3.75 | ok |
| U17 | 2 | SO/SIO1 | io | R2_QSPI_D1 | 0..3.38 |  | ok |
| U17 | 3 | WP#/SIO2 | io | R2_QSPI_D2 | 0..3.38 |  | ok |
| U17 | 4 | GND | ground | GND | 0 |  | ok |
| U17 | 5 | SI/SIO0 | io | R2_QSPI_D0 | 0..3.38 |  | ok |
| U17 | 6 | SCLK | input | R2_QSPI_CLK | 0..3.38 |  | ok |
| U17 | 7 | RESET#/SIO3 | io | R2_QSPI_D3 | 0..3.38 |  | ok |
| U17 | 8 | VCC | supply | R2_VIO | 3.25..3.38 | min 1.65 max 3.6 abs 4 | ok |
| U17 | 9 | EP | ground | GND | 0 |  | ok |
| U18 | A1 | VSS | ground | GND | 0 |  | ok |
| U18 | A2 | VSS | ground | GND | 0 |  | ok |
| U18 | A3 | GPIO_42 (DP11) | output | - | ? |  | nc |
| U18 | A4 | GPIO_44 (DP13) | output | - | ? |  | nc |
| U18 | A5 | VIN_SRAM | supply | R3_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U18 | A6 | VSSA | ground | GND | 0 |  | ok |
| U18 | A7 | CLKP | input | R3_CLK40 | 0..1.84 | max 1.95 abs 2 | ok |
| U18 | A8 | VSSA | ground | GND | 0 |  | ok |
| U18 | A9 | VOUT_14SYNTH | passive | R3_VOUT14_SYNTH | ? |  | ok |
| U18 | A10 | VOUT_14APLL | passive | R3_VOUT14_APLL | ? |  | ok |
| U18 | A11 | VSSA | ground | GND | 0 |  | ok |
| U18 | A12 | VIN_18VCO | supply | R3_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U18 | A13 | VSSA | ground | GND | 0 |  | ok |
| U18 | A14 | OSC_CLKOUT | output | R3_OSC_CLKOUT | 0..3.38 |  | ok |
| U18 | A15 | VSSA | ground | GND | 0 |  | ok |
| U18 | A16 | VBGAP | passive | R3_VBGAP | ? |  | ok |
| U18 | A17 | VSSA | ground | GND | 0 |  | ok |
| U18 | A18 | VSSA | ground | GND | 0 |  | ok |
| U18 | B1 | VIOIN_18 | supply | R3_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U18 | B2 | SPI_HOST_INTR | io | - | ? |  | nc |
| U18 | B3 | GPIO_40 (DP9) | output | - | ? |  | nc |
| U18 | B4 | GPIO_43 (DP12) | output | - | ? |  | nc |
| U18 | B5 | GPIO_46 (DP15) | output | - | ? |  | nc |
| U18 | B6 | VSSA | ground | GND | 0 |  | ok |
| U18 | B7 | CLKM | input | GND | 0 | max 1.95 abs 2 | ok |
| U18 | B8 | VSSA | ground | GND | 0 |  | ok |
| U18 | B9 | VSSA | ground | GND | 0 |  | ok |
| U18 | B10 | VSSA | ground | GND | 0 |  | ok |
| U18 | B11 | VSSA | ground | GND | 0 |  | ok |
| U18 | B12 | VSSA | ground | GND | 0 |  | ok |
| U18 | B13 | VSSA | ground | GND | 0 |  | ok |
| U18 | B14 | VSSA | ground | GND | 0 |  | ok |
| U18 | B15 | VSSA | ground | GND | 0 |  | ok |
| U18 | B16 | VSSA | ground | GND | 0 |  | ok |
| U18 | B17 | VSSA | ground | GND | 0 |  | ok |
| U18 | B18 | VSSA | ground | GND | 0 |  | ok |
| U18 | C1 | VNWA | supply | R3_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U18 | C2 | SPIA_CS_N | io | - | ? |  | nc |
| U18 | C3 | GPIO_39 (DP8) | output | - | ? |  | nc |
| U18 | C4 | GPIO_41 (DP10) | output | - | ? |  | nc |
| U18 | C5 | GPIO_45 (DP14) | output | - | ? |  | nc |
| U18 | C6 | VSSA | ground | GND | 0 |  | ok |
| U18 | C7 | VSSA | ground | GND | 0 |  | ok |
| U18 | C8 | VSSA | ground | GND | 0 |  | ok |
| U18 | C9 | ANAMUX / GPADC5 | analog | - | ? |  | nc |
| U18 | C10 | VSENSE / GPADC6 | analog | - | ? |  | nc |
| U18 | C11 | VIN_18VCO | supply | R3_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U18 | C12 | VSSA | ground | GND | 0 |  | ok |
| U18 | C13 | VSSA | ground | GND | 0 |  | ok |
| U18 | C14 | VSSA | ground | GND | 0 |  | ok |
| U18 | C15 | VIN_18CLK | supply | R3_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U18 | C16 | VSSA | ground | GND | 0 |  | ok |
| U18 | C17 | VSSA | ground | GND | 0 |  | ok |
| U18 | C18 | VIN_18CLK | supply | R3_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U18 | D1 | SPIA_MISO | io | - | ? |  | nc |
| U18 | D2 | SPIA_CLK | io | - | ? |  | nc |
| U18 | D3 | SPIB_CS_N | io | - | ? |  | nc |
| U18 | D16 | VSSA | ground | GND | 0 |  | ok |
| U18 | D17 | VSSA | ground | GND | 0 |  | ok |
| U18 | D18 | VSSA | ground | GND | 0 |  | ok |
| U18 | E1 | VDDIN | supply | R3_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U18 | E2 | SPIB_CLK | io | R3_LOGGER | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | E3 | VSS | ground | GND | 0 |  | ok |
| U18 | E16 | VSSA | ground | GND | 0 |  | ok |
| U18 | E17 | VSSA | ground | GND | 0 |  | ok |
| U18 | E18 | VSSA | ground | GND | 0 |  | ok |
| U18 | F1 | VIOIN_18 | supply | R3_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U18 | F2 | SPIA_MOSI | io | - | ? |  | nc |
| U18 | F3 | VSS | ground | GND | 0 |  | ok |
| U18 | F16 | VSSA | ground | GND | 0 |  | ok |
| U18 | F17 | VSSA | ground | GND | 0 |  | ok |
| U18 | F18 | VSSA | ground | GND | 0 |  | ok |
| U18 | G1 | SPIB_MOSI | io | - | ? |  | nc |
| U18 | G2 | QSPI[1] | io | R3_QSPI_D1_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | G3 | SPIB_MISO | io | - | ? |  | nc |
| U18 | G16 | VOUT_PA | supply | R3_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U18 | G17 | VOUT_PA | supply | R3_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U18 | G18 | VOUT_PA | supply | R3_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U18 | H1 | VIOIN | supply | R3_VIO | 3.25..3.38 | min 3.13 max 3.45 abs 3.8 | ok |
| U18 | H2 | QSPI_CLK | io | R3_QSPI_CLK_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | H3 | QSPI[0] | io | R3_QSPI_D0_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | H16 | VIN_13RF2 | supply | R3_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U18 | H17 | VIN_13RF2 | supply | R3_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U18 | H18 | VIN_13RF2 | supply | R3_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U18 | J1 | VDDIN | supply | R3_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U18 | J2 | QSPI_CS_N | io | R3_QSPI_CS_N | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | J3 | QSPI[2] | io | R3_QSPI_D2_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | J16 | VIN_13RF1 | supply | R3_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U18 | J17 | VIN_13RF1 | supply | R3_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U18 | J18 | VIN_13RF1 | supply | R3_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U18 | K1 | VIOIN_18 | supply | R3_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U18 | K2 | QSPI[3] | io | R3_QSPI_D3_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | K3 | GPIO_2 | io | R3_FRAME_START | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | K16 | VSSA | ground | GND | 0 |  | ok |
| U18 | K17 | VSSA | ground | GND | 0 |  | ok |
| U18 | K18 | VSSA | ground | GND | 0 |  | ok |
| U18 | L1 | GPIO_38 (DP7) | output | - | ? |  | nc |
| U18 | L2 | GPIO_37 (DP6) | output | - | ? |  | nc |
| U18 | L3 | GPIO_1 | io | - | ? |  | nc |
| U18 | L16 | VSSA | ground | GND | 0 |  | ok |
| U18 | L17 | VSSA | ground | GND | 0 |  | ok |
| U18 | L18 | VSSA | ground | GND | 0 |  | ok |
| U18 | M1 | GPIO_36 (DP5) | output | - | ? |  | nc |
| U18 | M2 | GPIO_0 | io | - | ? |  | nc |
| U18 | M3 | SYNC_OUT | io | R3_SOP1_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | M16 | VIN_18BB | supply | R3_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U18 | M17 | VIN_18BB | supply | R3_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U18 | M18 | VIN_18BB | supply | R3_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U18 | N1 | LVDS_TXM[0] | bus | R3_LVDS_D0_N | 0..2.55 |  | ok |
| U18 | N2 | LVDS_TXP[0] | bus | R3_LVDS_D0_P | 0..2.55 |  | ok |
| U18 | N3 | VSS | ground | GND | 0 |  | ok |
| U18 | N16 | VSSA | ground | GND | 0 |  | ok |
| U18 | N17 | VSSA | ground | GND | 0 |  | ok |
| U18 | N18 | VSSA | ground | GND | 0 |  | ok |
| U18 | P1 | LVDS_TXM[1] | bus | R3_LVDS_D1_N | 0..2.55 |  | ok |
| U18 | P2 | LVDS_TXP[1] | bus | R3_LVDS_D1_P | 0..2.55 |  | ok |
| U18 | P3 | VSS | ground | GND | 0 |  | ok |
| U18 | P16 | VSSA | ground | GND | 0 |  | ok |
| U18 | P17 | Analog Test2 / GPADC2 | analog | - | ? |  | nc |
| U18 | P18 | Analog Test1 / GPADC1 | analog | - | ? |  | nc |
| U18 | R1 | LVDS_CLKP | bus | R3_LVDS_CLK_P | 0..2.55 |  | ok |
| U18 | R2 | LVDS_CLKM | bus | R3_LVDS_CLK_N | 0..2.55 |  | ok |
| U18 | R3 | VSS | ground | GND | 0 |  | ok |
| U18 | R16 | VSSA | ground | GND | 0 |  | ok |
| U18 | R17 | VSSA | ground | GND | 0 |  | ok |
| U18 | R18 | Analog Test3 / GPADC3 | analog | - | ? |  | nc |
| U18 | T1 | LVDS_FRCLKP | bus | R3_LVDS_FRCLK_P | 0..2.55 |  | ok |
| U18 | T2 | LVDS_FRCLKM | bus | R3_LVDS_FRCLK_N | 0..2.55 |  | ok |
| U18 | T3 | TCK | input | R3_TCK | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | T4 | VSS | ground | GND | 0 |  | ok |
| U18 | T5 | VSS | ground | GND | 0 |  | ok |
| U18 | T6 | VSS | ground | GND | 0 |  | ok |
| U18 | T7 | VSS | ground | GND | 0 |  | ok |
| U18 | T8 | VSS | ground | GND | 0 |  | ok |
| U18 | T9 | VSS | ground | GND | 0 |  | ok |
| U18 | T10 | VSS | ground | GND | 0 |  | ok |
| U18 | T11 | VSS | ground | GND | 0 |  | ok |
| U18 | T12 | VSS | ground | GND | 0 |  | ok |
| U18 | T13 | VSS | ground | GND | 0 |  | ok |
| U18 | T14 | VSS | ground | GND | 0 |  | ok |
| U18 | T15 | VSS | ground | GND | 0 |  | ok |
| U18 | T16 | VSS | ground | GND | 0 |  | ok |
| U18 | T17 | VSSA | ground | GND | 0 |  | ok |
| U18 | T18 | Analog Test4 / GPADC4 | analog | - | ? |  | nc |
| U18 | U1 | VSS | ground | GND | 0 |  | ok |
| U18 | U2 | VIOIN_18DIFF | supply | R3_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U18 | U3 | GPIO_47 (DMM_CLK) | output | - | ? |  | nc |
| U18 | U4 | DMM_SYNC | output | - | ? |  | nc |
| U18 | U5 | GPIO_34 (DP3) | output | - | ? |  | nc |
| U18 | U6 | GPIO_32 (DP1) | output | - | ? |  | nc |
| U18 | U7 | GPIO_31 (DP0) | output | - | ? |  | nc |
| U18 | U8 | TMS | input | R3_TMS | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | U9 | TDI | input | R3_TDI | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | U10 | TDO | io | R3_SOP0_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | U11 | NRESET | input | R3_NRESET | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | U12 | SYNC_IN | io | R3_SYNC_IN | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | U13 | WARM_RESET | io | R3_WARM_RESET | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | U14 | NERROR_IN | input | R3_NERROR_IN | 3.25..3.38 | max 3.25 abs 3.55 | ok |
| U18 | U15 | NERROR_OUT | output | R3_NERROR_OUT | 0..3.38 |  | ok |
| U18 | U16 | RS232_TX | output | R3_UART_TX | 0..3.38 |  | ok |
| U18 | U17 | VSSA | ground | GND | 0 |  | ok |
| U18 | U18 | VSSA | ground | GND | 0 |  | ok |
| U18 | V1 | VSS | ground | GND | 0 |  | ok |
| U18 | V2 | VPP | nc | - | ? |  | nc |
| U18 | V3 | GPIO_35 (DP4) | output | - | ? |  | nc |
| U18 | V4 | VDDIN | supply | R3_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U18 | V5 | GPIO_33 (DP2) | output | - | ? |  | nc |
| U18 | V6 | VIN_SRAM | supply | R3_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U18 | V7 | VNWA | supply | R3_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U18 | V8 | VDDIN | supply | R3_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U18 | V9 | VIOIN | supply | R3_VIO | 3.25..3.38 | min 3.13 max 3.45 abs 3.8 | ok |
| U18 | V10 | PMIC_CLKOUT | io | R3_SOP2_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | V11 | VIOIN_18 | supply | R3_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U18 | V12 | VIN_SRAM | supply | R3_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U18 | V13 | MCU_CLKOUT | io | - | ? |  | nc |
| U18 | V14 | VNWA | supply | R3_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U18 | V15 | VDDIN | supply | R3_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U18 | V16 | RS232_RX | input | R3_RS232_RX | 0..3.38 | max 3.25 abs 3.55 | ok |
| U18 | V17 | VSSA | ground | GND | 0 |  | ok |
| U18 | V18 | VSSA | ground | GND | 0 |  | ok |
| U19 | 1 | MODE/SYNC | input | R3_1V0_MODE | 4.92..5.12 | max 6 abs 6.5 | ok |
| U19 | 2 | VIN | supply | 5V_RF | 4.92..5.12 | min 2.75 max 6 abs 6.5 | ok |
| U19 | 3 | SW | passive | R3_1V0_SW | 0.998..1.04 |  | ok |
| U19 | 4 | GND | ground | GND | 0 |  | ok |
| U19 | 5 | FB | analog | R3_1V0_FB | 0..1.04 | abs 4 | ok |
| U19 | 6 | SS/TR | passive | R3_1V0_SS | ? |  | ok |
| U19 | 7 | COMP/FSET | passive | R3_1V0_FSET | 0 |  | ok |
| U19 | 8 | EN | input | BUCK33_PGOOD | 3.25..3.38 | max 6 abs 6.5 | ok |
| U19 | 9 | PG | output | R3_NRESET | 0..3.38 |  | ok |
| U20 | 1 | VIN | supply | 5V_RF | 4.92..5.12 | min 2.7 max 6 abs 6.5 | ok |
| U20 | 2 | EN | input | BUCK33_PGOOD | 3.25..3.38 | max 6 abs 6.5 | ok |
| U20 | 3 | MODE/SYNC | input | R3_1V2_MODE | 4.92..5.12 | max 6 abs 6.5 | ok |
| U20 | 4 | COMP/FSET | passive | R3_1V2_FSET | 0 |  | ok |
| U20 | 5 | FB | analog | R3_1V2_FB | 0..1.29 | abs 6.5 | ok |
| U20 | 6 | PG | output | R3_NRESET | 0..3.38 |  | ok |
| U20 | 7 | SW | passive | R3_1V2_SW | 1.24..1.29 |  | ok |
| U20 | 8 | GND | ground | GND | 0 |  | ok |
| U21 | 1 | VIN | supply | 5V_RF | 4.92..5.12 | min 2.7 max 6 abs 6.5 | ok |
| U21 | 2 | EN | input | BUCK33_PGOOD | 3.25..3.38 | max 6 abs 6.5 | ok |
| U21 | 3 | MODE/SYNC | input | R3_1V8_MODE | 4.92..5.12 | max 6 abs 6.5 | ok |
| U21 | 4 | COMP/FSET | passive | R3_1V8_FSET | 0 |  | ok |
| U21 | 5 | FB | analog | R3_1V8_FB | 0..1.87 | abs 6.5 | ok |
| U21 | 6 | PG | output | R3_NRESET | 0..3.38 |  | ok |
| U21 | 7 | SW | passive | R3_1V8_SW | 1.8..1.87 |  | ok |
| U21 | 8 | GND | ground | GND | 0 |  | ok |
| U22 | 1 | CS# | input | R3_QSPI_CS_N | 0..3.38 | max 3.75 abs 3.75 | ok |
| U22 | 2 | SO/SIO1 | io | R3_QSPI_D1 | 0..3.38 |  | ok |
| U22 | 3 | WP#/SIO2 | io | R3_QSPI_D2 | 0..3.38 |  | ok |
| U22 | 4 | GND | ground | GND | 0 |  | ok |
| U22 | 5 | SI/SIO0 | io | R3_QSPI_D0 | 0..3.38 |  | ok |
| U22 | 6 | SCLK | input | R3_QSPI_CLK | 0..3.38 |  | ok |
| U22 | 7 | RESET#/SIO3 | io | R3_QSPI_D3 | 0..3.38 |  | ok |
| U22 | 8 | VCC | supply | R3_VIO | 3.25..3.38 | min 1.65 max 3.6 abs 4 | ok |
| U22 | 9 | EP | ground | GND | 0 |  | ok |
| U23 | A1 | VSS | ground | GND | 0 |  | ok |
| U23 | A2 | VSS | ground | GND | 0 |  | ok |
| U23 | A3 | GPIO_42 (DP11) | output | - | ? |  | nc |
| U23 | A4 | GPIO_44 (DP13) | output | - | ? |  | nc |
| U23 | A5 | VIN_SRAM | supply | R4_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U23 | A6 | VSSA | ground | GND | 0 |  | ok |
| U23 | A7 | CLKP | input | R4_CLK40 | 0..1.84 | max 1.95 abs 2 | ok |
| U23 | A8 | VSSA | ground | GND | 0 |  | ok |
| U23 | A9 | VOUT_14SYNTH | passive | R4_VOUT14_SYNTH | ? |  | ok |
| U23 | A10 | VOUT_14APLL | passive | R4_VOUT14_APLL | ? |  | ok |
| U23 | A11 | VSSA | ground | GND | 0 |  | ok |
| U23 | A12 | VIN_18VCO | supply | R4_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U23 | A13 | VSSA | ground | GND | 0 |  | ok |
| U23 | A14 | OSC_CLKOUT | output | R4_OSC_CLKOUT | 0..3.38 |  | ok |
| U23 | A15 | VSSA | ground | GND | 0 |  | ok |
| U23 | A16 | VBGAP | passive | R4_VBGAP | ? |  | ok |
| U23 | A17 | VSSA | ground | GND | 0 |  | ok |
| U23 | A18 | VSSA | ground | GND | 0 |  | ok |
| U23 | B1 | VIOIN_18 | supply | R4_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U23 | B2 | SPI_HOST_INTR | io | - | ? |  | nc |
| U23 | B3 | GPIO_40 (DP9) | output | - | ? |  | nc |
| U23 | B4 | GPIO_43 (DP12) | output | - | ? |  | nc |
| U23 | B5 | GPIO_46 (DP15) | output | - | ? |  | nc |
| U23 | B6 | VSSA | ground | GND | 0 |  | ok |
| U23 | B7 | CLKM | input | GND | 0 | max 1.95 abs 2 | ok |
| U23 | B8 | VSSA | ground | GND | 0 |  | ok |
| U23 | B9 | VSSA | ground | GND | 0 |  | ok |
| U23 | B10 | VSSA | ground | GND | 0 |  | ok |
| U23 | B11 | VSSA | ground | GND | 0 |  | ok |
| U23 | B12 | VSSA | ground | GND | 0 |  | ok |
| U23 | B13 | VSSA | ground | GND | 0 |  | ok |
| U23 | B14 | VSSA | ground | GND | 0 |  | ok |
| U23 | B15 | VSSA | ground | GND | 0 |  | ok |
| U23 | B16 | VSSA | ground | GND | 0 |  | ok |
| U23 | B17 | VSSA | ground | GND | 0 |  | ok |
| U23 | B18 | VSSA | ground | GND | 0 |  | ok |
| U23 | C1 | VNWA | supply | R4_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U23 | C2 | SPIA_CS_N | io | - | ? |  | nc |
| U23 | C3 | GPIO_39 (DP8) | output | - | ? |  | nc |
| U23 | C4 | GPIO_41 (DP10) | output | - | ? |  | nc |
| U23 | C5 | GPIO_45 (DP14) | output | - | ? |  | nc |
| U23 | C6 | VSSA | ground | GND | 0 |  | ok |
| U23 | C7 | VSSA | ground | GND | 0 |  | ok |
| U23 | C8 | VSSA | ground | GND | 0 |  | ok |
| U23 | C9 | ANAMUX / GPADC5 | analog | - | ? |  | nc |
| U23 | C10 | VSENSE / GPADC6 | analog | - | ? |  | nc |
| U23 | C11 | VIN_18VCO | supply | R4_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U23 | C12 | VSSA | ground | GND | 0 |  | ok |
| U23 | C13 | VSSA | ground | GND | 0 |  | ok |
| U23 | C14 | VSSA | ground | GND | 0 |  | ok |
| U23 | C15 | VIN_18CLK | supply | R4_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U23 | C16 | VSSA | ground | GND | 0 |  | ok |
| U23 | C17 | VSSA | ground | GND | 0 |  | ok |
| U23 | C18 | VIN_18CLK | supply | R4_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U23 | D1 | SPIA_MISO | io | - | ? |  | nc |
| U23 | D2 | SPIA_CLK | io | - | ? |  | nc |
| U23 | D3 | SPIB_CS_N | io | - | ? |  | nc |
| U23 | D16 | VSSA | ground | GND | 0 |  | ok |
| U23 | D17 | VSSA | ground | GND | 0 |  | ok |
| U23 | D18 | VSSA | ground | GND | 0 |  | ok |
| U23 | E1 | VDDIN | supply | R4_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U23 | E2 | SPIB_CLK | io | R4_LOGGER | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | E3 | VSS | ground | GND | 0 |  | ok |
| U23 | E16 | VSSA | ground | GND | 0 |  | ok |
| U23 | E17 | VSSA | ground | GND | 0 |  | ok |
| U23 | E18 | VSSA | ground | GND | 0 |  | ok |
| U23 | F1 | VIOIN_18 | supply | R4_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U23 | F2 | SPIA_MOSI | io | - | ? |  | nc |
| U23 | F3 | VSS | ground | GND | 0 |  | ok |
| U23 | F16 | VSSA | ground | GND | 0 |  | ok |
| U23 | F17 | VSSA | ground | GND | 0 |  | ok |
| U23 | F18 | VSSA | ground | GND | 0 |  | ok |
| U23 | G1 | SPIB_MOSI | io | - | ? |  | nc |
| U23 | G2 | QSPI[1] | io | R4_QSPI_D1_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | G3 | SPIB_MISO | io | - | ? |  | nc |
| U23 | G16 | VOUT_PA | supply | R4_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U23 | G17 | VOUT_PA | supply | R4_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U23 | G18 | VOUT_PA | supply | R4_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U23 | H1 | VIOIN | supply | R4_VIO | 3.25..3.38 | min 3.13 max 3.45 abs 3.8 | ok |
| U23 | H2 | QSPI_CLK | io | R4_QSPI_CLK_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | H3 | QSPI[0] | io | R4_QSPI_D0_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | H16 | VIN_13RF2 | supply | R4_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U23 | H17 | VIN_13RF2 | supply | R4_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U23 | H18 | VIN_13RF2 | supply | R4_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U23 | J1 | VDDIN | supply | R4_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U23 | J2 | QSPI_CS_N | io | R4_QSPI_CS_N | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | J3 | QSPI[2] | io | R4_QSPI_D2_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | J16 | VIN_13RF1 | supply | R4_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U23 | J17 | VIN_13RF1 | supply | R4_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U23 | J18 | VIN_13RF1 | supply | R4_1V0 | 0.998..1.04 | min 0.95 max 1.05 abs 1.4 | ok |
| U23 | K1 | VIOIN_18 | supply | R4_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U23 | K2 | QSPI[3] | io | R4_QSPI_D3_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | K3 | GPIO_2 | io | R4_FRAME_START | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | K16 | VSSA | ground | GND | 0 |  | ok |
| U23 | K17 | VSSA | ground | GND | 0 |  | ok |
| U23 | K18 | VSSA | ground | GND | 0 |  | ok |
| U23 | L1 | GPIO_38 (DP7) | output | - | ? |  | nc |
| U23 | L2 | GPIO_37 (DP6) | output | - | ? |  | nc |
| U23 | L3 | GPIO_1 | io | - | ? |  | nc |
| U23 | L16 | VSSA | ground | GND | 0 |  | ok |
| U23 | L17 | VSSA | ground | GND | 0 |  | ok |
| U23 | L18 | VSSA | ground | GND | 0 |  | ok |
| U23 | M1 | GPIO_36 (DP5) | output | - | ? |  | nc |
| U23 | M2 | GPIO_0 | io | - | ? |  | nc |
| U23 | M3 | SYNC_OUT | io | R4_SOP1_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | M16 | VIN_18BB | supply | R4_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U23 | M17 | VIN_18BB | supply | R4_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U23 | M18 | VIN_18BB | supply | R4_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U23 | N1 | LVDS_TXM[0] | bus | R4_LVDS_D0_N | 0..2.55 |  | ok |
| U23 | N2 | LVDS_TXP[0] | bus | R4_LVDS_D0_P | 0..2.55 |  | ok |
| U23 | N3 | VSS | ground | GND | 0 |  | ok |
| U23 | N16 | VSSA | ground | GND | 0 |  | ok |
| U23 | N17 | VSSA | ground | GND | 0 |  | ok |
| U23 | N18 | VSSA | ground | GND | 0 |  | ok |
| U23 | P1 | LVDS_TXM[1] | bus | R4_LVDS_D1_N | 0..2.55 |  | ok |
| U23 | P2 | LVDS_TXP[1] | bus | R4_LVDS_D1_P | 0..2.55 |  | ok |
| U23 | P3 | VSS | ground | GND | 0 |  | ok |
| U23 | P16 | VSSA | ground | GND | 0 |  | ok |
| U23 | P17 | Analog Test2 / GPADC2 | analog | - | ? |  | nc |
| U23 | P18 | Analog Test1 / GPADC1 | analog | - | ? |  | nc |
| U23 | R1 | LVDS_CLKP | bus | R4_LVDS_CLK_P | 0..2.55 |  | ok |
| U23 | R2 | LVDS_CLKM | bus | R4_LVDS_CLK_N | 0..2.55 |  | ok |
| U23 | R3 | VSS | ground | GND | 0 |  | ok |
| U23 | R16 | VSSA | ground | GND | 0 |  | ok |
| U23 | R17 | VSSA | ground | GND | 0 |  | ok |
| U23 | R18 | Analog Test3 / GPADC3 | analog | - | ? |  | nc |
| U23 | T1 | LVDS_FRCLKP | bus | R4_LVDS_FRCLK_P | 0..2.55 |  | ok |
| U23 | T2 | LVDS_FRCLKM | bus | R4_LVDS_FRCLK_N | 0..2.55 |  | ok |
| U23 | T3 | TCK | input | R4_TCK | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | T4 | VSS | ground | GND | 0 |  | ok |
| U23 | T5 | VSS | ground | GND | 0 |  | ok |
| U23 | T6 | VSS | ground | GND | 0 |  | ok |
| U23 | T7 | VSS | ground | GND | 0 |  | ok |
| U23 | T8 | VSS | ground | GND | 0 |  | ok |
| U23 | T9 | VSS | ground | GND | 0 |  | ok |
| U23 | T10 | VSS | ground | GND | 0 |  | ok |
| U23 | T11 | VSS | ground | GND | 0 |  | ok |
| U23 | T12 | VSS | ground | GND | 0 |  | ok |
| U23 | T13 | VSS | ground | GND | 0 |  | ok |
| U23 | T14 | VSS | ground | GND | 0 |  | ok |
| U23 | T15 | VSS | ground | GND | 0 |  | ok |
| U23 | T16 | VSS | ground | GND | 0 |  | ok |
| U23 | T17 | VSSA | ground | GND | 0 |  | ok |
| U23 | T18 | Analog Test4 / GPADC4 | analog | - | ? |  | nc |
| U23 | U1 | VSS | ground | GND | 0 |  | ok |
| U23 | U2 | VIOIN_18DIFF | supply | R4_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U23 | U3 | GPIO_47 (DMM_CLK) | output | - | ? |  | nc |
| U23 | U4 | DMM_SYNC | output | - | ? |  | nc |
| U23 | U5 | GPIO_34 (DP3) | output | - | ? |  | nc |
| U23 | U6 | GPIO_32 (DP1) | output | - | ? |  | nc |
| U23 | U7 | GPIO_31 (DP0) | output | - | ? |  | nc |
| U23 | U8 | TMS | input | R4_TMS | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | U9 | TDI | input | R4_TDI | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | U10 | TDO | io | R4_SOP0_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | U11 | NRESET | input | R4_NRESET | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | U12 | SYNC_IN | io | R4_SYNC_IN | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | U13 | WARM_RESET | io | R4_WARM_RESET | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | U14 | NERROR_IN | input | R4_NERROR_IN | 3.25..3.38 | max 3.25 abs 3.55 | ok |
| U23 | U15 | NERROR_OUT | output | R4_NERROR_OUT | 0..3.38 |  | ok |
| U23 | U16 | RS232_TX | output | R4_UART_TX | 0..3.38 |  | ok |
| U23 | U17 | VSSA | ground | GND | 0 |  | ok |
| U23 | U18 | VSSA | ground | GND | 0 |  | ok |
| U23 | V1 | VSS | ground | GND | 0 |  | ok |
| U23 | V2 | VPP | nc | - | ? |  | nc |
| U23 | V3 | GPIO_35 (DP4) | output | - | ? |  | nc |
| U23 | V4 | VDDIN | supply | R4_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U23 | V5 | GPIO_33 (DP2) | output | - | ? |  | nc |
| U23 | V6 | VIN_SRAM | supply | R4_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U23 | V7 | VNWA | supply | R4_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U23 | V8 | VDDIN | supply | R4_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U23 | V9 | VIOIN | supply | R4_VIO | 3.25..3.38 | min 3.13 max 3.45 abs 3.8 | ok |
| U23 | V10 | PMIC_CLKOUT | io | R4_SOP2_B | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | V11 | VIOIN_18 | supply | R4_V18 | 1.77..1.87 | min 1.71 max 1.9 abs 2 | ok |
| U23 | V12 | VIN_SRAM | supply | R4_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U23 | V13 | MCU_CLKOUT | io | - | ? |  | nc |
| U23 | V14 | VNWA | supply | R4_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U23 | V15 | VDDIN | supply | R4_V12 | 1.21..1.29 | min 1.14 max 1.32 abs 1.4 | ok |
| U23 | V16 | RS232_RX | input | R4_RS232_RX | 0..3.38 | max 3.25 abs 3.55 | ok |
| U23 | V17 | VSSA | ground | GND | 0 |  | ok |
| U23 | V18 | VSSA | ground | GND | 0 |  | ok |
| U24 | 1 | MODE/SYNC | input | R4_1V0_MODE | 4.92..5.12 | max 6 abs 6.5 | ok |
| U24 | 2 | VIN | supply | 5V_RF | 4.92..5.12 | min 2.75 max 6 abs 6.5 | ok |
| U24 | 3 | SW | passive | R4_1V0_SW | 0.998..1.04 |  | ok |
| U24 | 4 | GND | ground | GND | 0 |  | ok |
| U24 | 5 | FB | analog | R4_1V0_FB | 0..1.04 | abs 4 | ok |
| U24 | 6 | SS/TR | passive | R4_1V0_SS | ? |  | ok |
| U24 | 7 | COMP/FSET | passive | R4_1V0_FSET | 0 |  | ok |
| U24 | 8 | EN | input | BUCK33_PGOOD | 3.25..3.38 | max 6 abs 6.5 | ok |
| U24 | 9 | PG | output | R4_NRESET | 0..3.38 |  | ok |
| U25 | 1 | VIN | supply | 5V_RF | 4.92..5.12 | min 2.7 max 6 abs 6.5 | ok |
| U25 | 2 | EN | input | BUCK33_PGOOD | 3.25..3.38 | max 6 abs 6.5 | ok |
| U25 | 3 | MODE/SYNC | input | R4_1V2_MODE | 4.92..5.12 | max 6 abs 6.5 | ok |
| U25 | 4 | COMP/FSET | passive | R4_1V2_FSET | 0 |  | ok |
| U25 | 5 | FB | analog | R4_1V2_FB | 0..1.29 | abs 6.5 | ok |
| U25 | 6 | PG | output | R4_NRESET | 0..3.38 |  | ok |
| U25 | 7 | SW | passive | R4_1V2_SW | 1.24..1.29 |  | ok |
| U25 | 8 | GND | ground | GND | 0 |  | ok |
| U26 | 1 | VIN | supply | 5V_RF | 4.92..5.12 | min 2.7 max 6 abs 6.5 | ok |
| U26 | 2 | EN | input | BUCK33_PGOOD | 3.25..3.38 | max 6 abs 6.5 | ok |
| U26 | 3 | MODE/SYNC | input | R4_1V8_MODE | 4.92..5.12 | max 6 abs 6.5 | ok |
| U26 | 4 | COMP/FSET | passive | R4_1V8_FSET | 0 |  | ok |
| U26 | 5 | FB | analog | R4_1V8_FB | 0..1.87 | abs 6.5 | ok |
| U26 | 6 | PG | output | R4_NRESET | 0..3.38 |  | ok |
| U26 | 7 | SW | passive | R4_1V8_SW | 1.8..1.87 |  | ok |
| U26 | 8 | GND | ground | GND | 0 |  | ok |
| U27 | 1 | CS# | input | R4_QSPI_CS_N | 0..3.38 | max 3.75 abs 3.75 | ok |
| U27 | 2 | SO/SIO1 | io | R4_QSPI_D1 | 0..3.38 |  | ok |
| U27 | 3 | WP#/SIO2 | io | R4_QSPI_D2 | 0..3.38 |  | ok |
| U27 | 4 | GND | ground | GND | 0 |  | ok |
| U27 | 5 | SI/SIO0 | io | R4_QSPI_D0 | 0..3.38 |  | ok |
| U27 | 6 | SCLK | input | R4_QSPI_CLK | 0..3.38 |  | ok |
| U27 | 7 | RESET#/SIO3 | io | R4_QSPI_D3 | 0..3.38 |  | ok |
| U27 | 8 | VCC | supply | R4_VIO | 3.25..3.38 | min 1.65 max 3.6 abs 4 | ok |
| U27 | 9 | EP | ground | GND | 0 |  | ok |
| U28 | G11 | DONE | io | FPGA_DONE | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | V12 | TCK | input | FPGA_TCK | ? | max 3.45 abs 3.8 | ? |
| U28 | E12 | VCCBATT | input | GND | 0 | max 1.89 abs 2 | ok |
| U28 | M9 | VN | analog | GND | 0 | max 1 abs 2 | ok |
| U28 | M10 | VREFP | analog | GND | 0 | max 1 abs 2 | ok |
| U28 | K9 | GNDADC_0 | ground | GND | 0 |  | ok |
| U28 | K10 | VCCADC | supply | 1V8_FPGA | 1.77..1.84 | min 1.71 max 1.89 abs 2 | ok |
| U28 | N10 | DXP | analog | GND | 0 | max 1 abs 2 | ok |
| U28 | L12 | CCLK | output | FPGA_CCLK | 0..3.38 |  | ok |
| U28 | L10 | VP | analog | GND | 0 | max 1 abs 2 | ok |
| U28 | L9 | VREFN | analog | GND | 0 | max 1 abs 2 | ok |
| U28 | N9 | DXN | analog | GND | 0 | max 1 abs 2 | ok |
| U28 | U13 | TDO | output | FPGA_TDO | 0..3.38 |  | ok |
| U28 | R13 | TDI | input | FPGA_TDI | ? | max 3.45 abs 3.8 | ? |
| U28 | U12 | INIT_B | io | FPGA_INIT_B | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | U10 | M1 | input | FPGA_M1 | 0 | max 3.45 abs 3.8 | ok |
| U28 | U11 | M0 | input | FPGA_M0 | 3.25..3.38 | max 3.45 abs 3.8 | ok |
| U28 | T13 | TMS | input | FPGA_TMS | ? | max 3.45 abs 3.8 | ? |
| U28 | N12 | PROGRAM_B | input | FPGA_PROGRAM_B | 3.25..3.38 | max 3.45 abs 3.8 | ok |
| U28 | U8 | CFGBVS | input | 3V3 | 3.25..3.38 | max 3.58 abs 3.93 | ok |
| U28 | U9 | M2 | input | FPGA_M2 | 0 | max 3.45 abs 3.8 | ok |
| U28 | Y17 | IO_0_13 | io | IMU_INT2 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | Y16 | IO_L1P_T0_13 | io | PDA_CH6 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AA16 | IO_L1N_T0_13 | io | PDA_CH7 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AB16 | IO_L2P_T0_13 | io | CAM_Y7 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AB17 | IO_L2N_T0_13 | io | CAM_VSYNC | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AA13 | IO_L3P_T0_DQS_13 | io | CAM_Y5 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AB13 | IO_L3N_T0_DQS_13 | io | CAM_Y4 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AA15 | IO_L4P_T0_13 | io | CAM_XCLK_F | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AB15 | IO_L4N_T0_13 | io | CAM_Y3 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | Y13 | IO_L5P_T0_13 | io | PDA_CH8 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AA14 | IO_L5N_T0_13 | io | PDA_CH9 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | W14 | IO_L6P_T0_13 | io | CAM_PWDN | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | Y14 | IO_L6N_T0_VREF_13 | io | CAM_Y9 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AB11 | IO_L7P_T1_13 | io | CAM_Y0 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AB12 | IO_L7N_T1_13 | io | CAM_Y1 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AA9 | IO_L8P_T1_13 | io | - | ? |  | nc |
| U28 | AB10 | IO_L8N_T1_13 | io | - | ? |  | nc |
| U28 | AA10 | IO_L9P_T1_DQS_13 | io | PDA_CH4 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AA11 | IO_L9N_T1_DQS_13 | io | PDA_CH5 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | V10 | IO_L10P_T1_13 | io | - | ? |  | nc |
| U28 | W10 | IO_L10N_T1_13 | io | - | ? |  | nc |
| U28 | Y11 | IO_L11P_T1_SRCC_13 | io | CAM_Y2 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | Y12 | IO_L11N_T1_SRCC_13 | io | CAM_Y6 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | W11 | IO_L12P_T1_MRCC_13 | io | CAM_PCLK | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | W12 | IO_L12N_T1_MRCC_13 | io | CAM_Y8 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | V13 | IO_L13P_T2_MRCC_13 | io | CAM_HREF | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | V14 | IO_L13N_T2_MRCC_13 | io | CAM_RESET | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | U15 | IO_L14P_T2_SRCC_13 | io | CAM_PWR_EN | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | V15 | IO_L14N_T2_SRCC_13 | io | CAM_SIOC | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | T14 | IO_L15P_T2_DQS_13 | io | CAM_SIOD | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | T15 | IO_L15N_T2_DQS_13 | io | IMU_MOSI | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | W15 | IO_L16P_T2_13 | io | IMU_CS_N | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | W16 | IO_L16N_T2_13 | io | IMU_SCK | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | T16 | IO_L17P_T2_13 | io | IMU_MISO | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | U16 | IO_L17N_T2_13 | io | IMU_INT1 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | P20 | IO_0_14 | io | R3_SOP1 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | P22 | IO_L1P_T0_D00_MOSI_14 | io | FLASH_D0 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | R22 | IO_L1N_T0_D01_DIN_14 | io | FLASH_D1 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | P21 | IO_L2P_T0_D02_14 | io | FLASH_D2 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | R21 | IO_L2N_T0_D03_14 | io | FLASH_D3 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | U22 | IO_L3P_T0_DQS_PUDC_B_14 | input | FPGA_PUDC_B | 3.25..3.38 | max 3.45 abs 3.8 | ok |
| U28 | V22 | IO_L3N_T0_DQS_EMCCLK_14 | io | R3_NERROR_OUT | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | T21 | IO_L4P_T0_D04_14 | io | R3_SOP2 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | U21 | IO_L4N_T0_D05_14 | io | R3_UART_RX | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | P19 | IO_L5P_T0_D06_14 | io | R3_FRAME_START | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | R19 | IO_L5N_T0_D07_14 | io | R3_NRESET | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | T19 | IO_L6P_T0_FCS_B_14 | io | FLASH_CS_N | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | T20 | IO_L6N_T0_D08_VREF_14 | io | R3_SOP0 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | W21 | IO_L7P_T1_D09_14 | io | R4_TCK | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | W22 | IO_L7N_T1_D10_14 | io | R4_UART_RX | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AA20 | IO_L8P_T1_D11_14 | io | R4_SYNC_IN | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AA21 | IO_L8N_T1_D12_14 | io | R4_NRESET | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | Y21 | IO_L9P_T1_DQS_14 | io | R4_SOP1 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | Y22 | IO_L9N_T1_DQS_D13_14 | io | R4_SOP2 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AB21 | IO_L10P_T1_D14_14 | io | CAN_TX | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AB22 | IO_L10N_T1_D15_14 | io | R4_SOP0 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | U20 | IO_L11P_T1_SRCC_14 | io | ETH_REFCLK | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | V20 | IO_L11N_T1_SRCC_14 | io | R3_UART_TX | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | W19 | IO_L12P_T1_MRCC_14 | io | CLK40_FPGA | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | W20 | IO_L12N_T1_MRCC_14 | io | - | ? |  | nc |
| U28 | Y18 | IO_L13P_T2_MRCC_14 | io | R4_TMS | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | Y19 | IO_L13N_T2_MRCC_14 | io | R4_WARM_RESET | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | V18 | IO_L14P_T2_SRCC_14 | io | R4_TDI | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | V19 | IO_L14N_T2_SRCC_14 | io | CAN_RX | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AA19 | IO_L15P_T2_DQS_RDWR_B_14 | io | R4_UART_TX | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AB20 | IO_L15N_T2_DQS_DOUT_CSO_B_14 | io | R4_NERROR_OUT | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | V17 | IO_L16P_T2_CSI_B_14 | io | R3_TDI | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | W17 | IO_L16N_T2_A15_D31_14 | io | ETH_TXD0 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AA18 | IO_L17P_T2_A14_D30_14 | io | R4_LOGGER | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | AB18 | IO_L17N_T2_A13_D29_14 | io | R4_FRAME_START | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | U17 | IO_L18P_T2_A12_D28_14 | io | R3_TMS | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | U18 | IO_L18N_T2_A11_D27_14 | io | R3_WARM_RESET | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | P14 | IO_L19P_T3_A10_D26_14 | io | - | ? |  | nc |
| U28 | R14 | IO_L19N_T3_A09_D25_VREF_14 | io | - | ? |  | nc |
| U28 | R18 | IO_L20P_T3_A08_D24_14 | io | R3_SYNC_IN | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | T18 | IO_L20N_T3_A07_D23_14 | io | R3_LOGGER | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | N17 | IO_L21P_T3_DQS_14 | io | ETH_MDC | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | P17 | IO_L21N_T3_DQS_A06_D22_14 | io | ETH_TXD1 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | P15 | IO_L22P_T3_A05_D21_14 | io | ETH_RXD1 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | R16 | IO_L22N_T3_A04_D20_14 | io | R3_TCK | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | N13 | IO_L23P_T3_A03_D19_14 | io | ETH_MDIO | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | N14 | IO_L23N_T3_A02_D18_14 | io | - | ? |  | nc |
| U28 | P16 | IO_L24P_T3_A01_D17_14 | io | ETH_RXD0 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | R17 | IO_L24N_T3_A00_D16_14 | io | ETH_TX_EN | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | N15 | IO_25_14 | io | ETH_CRS_DV | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | J16 | IO_0_15 | io | - | ? |  | nc |
| U28 | H13 | IO_L1P_T0_AD0P_15 | io | - | ? |  | nc |
| U28 | G13 | IO_L1N_T0_AD0N_15 | io | - | ? |  | nc |
| U28 | G15 | IO_L2P_T0_AD8P_15 | io | - | ? |  | nc |
| U28 | G16 | IO_L2N_T0_AD8N_15 | io | - | ? |  | nc |
| U28 | J14 | IO_L3P_T0_DQS_AD1P_15 | io | - | ? |  | nc |
| U28 | H14 | IO_L3N_T0_DQS_AD1N_15 | io | - | ? |  | nc |
| U28 | G17 | IO_L4P_T0_15 | io | R2_LVDS_FRCLK_N | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | G18 | IO_L4N_T0_15 | io | R2_LVDS_FRCLK_P | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | J15 | IO_L5P_T0_AD9P_15 | io | - | ? |  | nc |
| U28 | H15 | IO_L5N_T0_AD9N_15 | io | - | ? |  | nc |
| U28 | H17 | IO_L6P_T0_15 | io | R2_LVDS_D0_P | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | H18 | IO_L6N_T0_VREF_15 | io | R2_LVDS_D0_N | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | J22 | IO_L7P_T1_AD2P_15 | io | R1_LVDS_FRCLK_N | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | H22 | IO_L7N_T1_AD2N_15 | io | R1_LVDS_FRCLK_P | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | H20 | IO_L8P_T1_AD10P_15 | io | R2_LVDS_D1_N | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | G20 | IO_L8N_T1_AD10N_15 | io | R2_LVDS_D1_P | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | K21 | IO_L9P_T1_DQS_AD3P_15 | io | R1_LVDS_D0_N | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | K22 | IO_L9N_T1_DQS_AD3N_15 | io | R1_LVDS_D0_P | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | M21 | IO_L10P_T1_AD11P_15 | io | R3_LVDS_FRCLK_N | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | L21 | IO_L10N_T1_AD11N_15 | io | R3_LVDS_FRCLK_P | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | J20 | IO_L11P_T1_SRCC_15 | io | R3_LVDS_CLK_N | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | J21 | IO_L11N_T1_SRCC_15 | io | R3_LVDS_CLK_P | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | J19 | IO_L12P_T1_MRCC_15 | io | R1_LVDS_CLK_N | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | H19 | IO_L12N_T1_MRCC_15 | io | R1_LVDS_CLK_P | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | K18 | IO_L13P_T2_MRCC_15 | io | R2_LVDS_CLK_N | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | K19 | IO_L13N_T2_MRCC_15 | io | R2_LVDS_CLK_P | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | L19 | IO_L14P_T2_SRCC_15 | io | R4_LVDS_CLK_P | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | L20 | IO_L14N_T2_SRCC_15 | io | R4_LVDS_CLK_N | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | N22 | IO_L15P_T2_DQS_15 | io | R3_LVDS_D0_P | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | M22 | IO_L15N_T2_DQS_ADV_B_15 | io | R3_LVDS_D0_N | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | M18 | IO_L16P_T2_A28_15 | io | R4_LVDS_FRCLK_P | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | L18 | IO_L16N_T2_A27_15 | io | R4_LVDS_FRCLK_N | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | N18 | IO_L17P_T2_A26_15 | io | R4_LVDS_D0_N | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | N19 | IO_L17N_T2_A25_15 | io | R4_LVDS_D0_P | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | N20 | IO_L18P_T2_A24_15 | io | R4_LVDS_D1_N | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | M20 | IO_L18N_T2_A23_15 | io | R4_LVDS_D1_P | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | K13 | IO_L19P_T3_A22_15 | io | - | ? |  | nc |
| U28 | K14 | IO_L19N_T3_A21_VREF_15 | io | - | ? |  | nc |
| U28 | M13 | IO_L20P_T3_A20_15 | io | - | ? |  | nc |
| U28 | L13 | IO_L20N_T3_A19_15 | io | - | ? |  | nc |
| U28 | K17 | IO_L21P_T3_DQS_15 | io | R1_LVDS_D1_P | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | J17 | IO_L21N_T3_DQS_A18_15 | io | R1_LVDS_D1_N | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | L14 | IO_L22P_T3_A17_15 | io | - | ? |  | nc |
| U28 | L15 | IO_L22N_T3_A16_15 | io | - | ? |  | nc |
| U28 | L16 | IO_L23P_T3_FOE_B_15 | io | R3_LVDS_D1_P | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | K16 | IO_L23N_T3_FWE_B_15 | io | R3_LVDS_D1_N | 0..2.55 | max 2.65 abs 3 | ok |
| U28 | M15 | IO_L24P_T3_RS1_15 | io | - | ? |  | nc |
| U28 | M16 | IO_L24N_T3_RS0_15 | io | - | ? |  | nc |
| U28 | M17 | IO_25_15 | io | - | ? |  | nc |
| U28 | F15 | IO_0_16 | io | - | ? |  | nc |
| U28 | F13 | IO_L1P_T0_16 | io | - | ? |  | nc |
| U28 | F14 | IO_L1N_T0_16 | io | - | ? |  | nc |
| U28 | F16 | IO_L2P_T0_16 | io | R1_TDI | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | E17 | IO_L2N_T0_16 | io | R1_FRAME_START | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | C14 | IO_L3P_T0_DQS_16 | io | - | ? |  | nc |
| U28 | C15 | IO_L3N_T0_DQS_16 | io | - | ? |  | nc |
| U28 | E13 | IO_L4P_T0_16 | io | - | ? |  | nc |
| U28 | E14 | IO_L4N_T0_16 | io | R1_TCK | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | E16 | IO_L5P_T0_16 | io | R1_TMS | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | D16 | IO_L5N_T0_16 | io | - | ? |  | nc |
| U28 | D14 | IO_L6P_T0_16 | io | - | ? |  | nc |
| U28 | D15 | IO_L6N_T0_VREF_16 | io | - | ? |  | nc |
| U28 | B15 | IO_L7P_T1_16 | io | - | ? |  | nc |
| U28 | B16 | IO_L7N_T1_16 | io | - | ? |  | nc |
| U28 | C13 | IO_L8P_T1_16 | io | - | ? |  | nc |
| U28 | B13 | IO_L8N_T1_16 | io | R2_TCK | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | A15 | IO_L9P_T1_DQS_16 | io | ETH_RESET_N | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | A16 | IO_L9N_T1_DQS_16 | io | ETH_INT_N | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | A13 | IO_L10P_T1_16 | io | R2_TMS | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | A14 | IO_L10N_T1_16 | io | R2_TDI | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | B17 | IO_L11P_T1_SRCC_16 | io | - | ? |  | nc |
| U28 | B18 | IO_L11N_T1_SRCC_16 | io | R2_FRAME_START | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | D17 | IO_L12P_T1_MRCC_16 | io | - | ? |  | nc |
| U28 | C17 | IO_L12N_T1_MRCC_16 | io | - | ? |  | nc |
| U28 | C18 | IO_L13P_T2_MRCC_16 | io | LED0 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | C19 | IO_L13N_T2_MRCC_16 | io | LED1 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | E19 | IO_L14P_T2_SRCC_16 | io | R1_SYNC_IN | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | D19 | IO_L14N_T2_SRCC_16 | io | R2_WARM_RESET | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | F18 | IO_L15P_T2_DQS_16 | io | R1_NERROR_OUT | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | E18 | IO_L15N_T2_DQS_16 | io | R1_WARM_RESET | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | B20 | IO_L16P_T2_16 | io | R2_UART_RX | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | A20 | IO_L16N_T2_16 | io | R2_SYNC_IN | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | A18 | IO_L17P_T2_16 | io | R2_NRESET | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | A19 | IO_L17N_T2_16 | io | R2_SOP2 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | F19 | IO_L18P_T2_16 | io | R1_UART_TX | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | F20 | IO_L18N_T2_16 | io | BTN_RST_N | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | D20 | IO_L19P_T3_16 | io | LED3 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | C20 | IO_L19N_T3_VREF_16 | io | LED2 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | C22 | IO_L20P_T3_16 | io | R2_SOP0 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | B22 | IO_L20N_T3_16 | io | R2_UART_TX | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | B21 | IO_L21P_T3_DQS_16 | io | R2_NERROR_OUT | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | A21 | IO_L21N_T3_DQS_16 | io | R2_LOGGER | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | E22 | IO_L22P_T3_16 | io | R1_NRESET | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | D22 | IO_L22N_T3_16 | io | R1_LOGGER | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | E21 | IO_L23P_T3_16 | io | R1_UART_RX | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | D21 | IO_L23N_T3_16 | io | R2_SOP1 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | G21 | IO_L24P_T3_16 | io | R1_SOP1 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | G22 | IO_L24N_T3_16 | io | R1_SOP2 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | F21 | IO_25_16 | io | R1_SOP0 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | T3 | IO_0_34 | io | DDR_WE_N | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | T1 | IO_L1P_T0_34 | io | DDR_A7 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | U1 | IO_L1N_T0_34 | io | DDR_A9 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | U2 | IO_L2P_T0_34 | io | DDR_BA1 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | V2 | IO_L2N_T0_34 | io | DDR_A5 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | R3 | IO_L3P_T0_DQS_34 | io | DDR_CK_P | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | R2 | IO_L3N_T0_DQS_34 | io | DDR_CK_N | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | W2 | IO_L4P_T0_34 | io | DDR_A2 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | Y2 | IO_L4N_T0_34 | io | DDR_A1 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | W1 | IO_L5P_T0_34 | io | DDR_A11 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | Y1 | IO_L5N_T0_34 | io | DDR_A6 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | U3 | IO_L6P_T0_34 | io | DDR_BA0 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | V3 | IO_L6N_T0_VREF_34 | io | DDR_BA2 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | AA1 | IO_L7P_T1_34 | io | DDR_A13 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | AB1 | IO_L7N_T1_34 | io | DDR_A8 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | AB3 | IO_L8P_T1_34 | io | DDR_A12 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | AB2 | IO_L8N_T1_34 | io | DDR_A4 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | Y3 | IO_L9P_T1_DQS_34 | io | DDR_A3 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | AA3 | IO_L9N_T1_DQS_34 | io | DDR_A0 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | AA5 | IO_L10P_T1_34 | io | DDR_RAS_N | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | AB5 | IO_L10N_T1_34 | io | DDR_ODT | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | Y4 | IO_L11P_T1_SRCC_34 | io | DDR_CS_N | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | AA4 | IO_L11N_T1_SRCC_34 | io | DDR_A10 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | V4 | IO_L12P_T1_MRCC_34 | io | DDR_CAS_N | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | W4 | IO_L12N_T1_MRCC_34 | io | DDR_CKE | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | R4 | IO_L13P_T2_MRCC_34 | io | - | ? |  | nc |
| U28 | T4 | IO_L13N_T2_MRCC_34 | io | DDR_DQ5 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | T5 | IO_L14P_T2_SRCC_34 | io | DDR_DQ6 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | U5 | IO_L14N_T2_SRCC_34 | io | DDR_DQ4 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | W6 | IO_L15P_T2_DQS_34 | io | DDR_DQS0_P | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | W5 | IO_L15N_T2_DQS_34 | io | DDR_DQS0_N | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | U6 | IO_L16P_T2_34 | io | DDR_DM0 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | V5 | IO_L16N_T2_34 | io | DDR_DQ7 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | R6 | IO_L17P_T2_34 | io | DDR_DQ0 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | T6 | IO_L17N_T2_34 | io | DDR_DQ2 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | Y6 | IO_L18P_T2_34 | io | DDR_DQ1 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | AA6 | IO_L18N_T2_34 | io | DDR_DQ3 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | V7 | IO_L19P_T3_34 | io | DDR_RESET_N | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | W7 | IO_L19N_T3_VREF_34 | io | DDR_DQ9 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | AB7 | IO_L20P_T3_34 | io | DDR_DQ10 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | AB6 | IO_L20N_T3_34 | io | DDR_DQ8 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | V9 | IO_L21P_T3_DQS_34 | io | DDR_DQS1_P | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | V8 | IO_L21N_T3_DQS_34 | io | DDR_DQS1_N | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | AA8 | IO_L22P_T3_34 | io | DDR_DQ12 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | AB8 | IO_L22N_T3_34 | io | DDR_DQ14 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | Y8 | IO_L23P_T3_34 | io | DDR_DQ11 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | Y7 | IO_L23N_T3_34 | io | DDR_DM1 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | W9 | IO_L24P_T3_34 | io | DDR_DQ13 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | Y9 | IO_L24N_T3_34 | io | DDR_DQ15 | 0..1.37 | max 1.52 abs 1.87 | ok |
| U28 | U7 | IO_25_34 | io | - | ? |  | nc |
| U28 | F4 | IO_0_35 | io | FT_BE0 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | B1 | IO_L1P_T0_AD4P_35 | io | FT_DATA28 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | A1 | IO_L1N_T0_AD4N_35 | io | FT_DATA30 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | C2 | IO_L2P_T0_AD12P_35 | io | FT_DATA29 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | B2 | IO_L2N_T0_AD12N_35 | io | FT_DATA31 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | E1 | IO_L3P_T0_DQS_AD5P_35 | io | FT_DATA22 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | D1 | IO_L3N_T0_DQS_AD5N_35 | io | FT_BE3 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | E2 | IO_L4P_T0_35 | io | FT_DATA24 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | D2 | IO_L4N_T0_35 | io | FT_DATA26 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | G1 | IO_L5P_T0_AD13P_35 | io | FT_DATA17 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | F1 | IO_L5N_T0_AD13N_35 | io | FT_DATA19 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | F3 | IO_L6P_T0_35 | io | FT_BE2 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | E3 | IO_L6N_T0_VREF_35 | io | FT_DATA27 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | K1 | IO_L7P_T1_AD6P_35 | io | FT_DATA12 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | J1 | IO_L7N_T1_AD6N_35 | io | FT_DATA15 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | H2 | IO_L8P_T1_AD14P_35 | io | FT_OE_N | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | G2 | IO_L8N_T1_AD14N_35 | io | FT_WR_N | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | K2 | IO_L9P_T1_DQS_AD7P_35 | io | FT_DATA14 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | J2 | IO_L9N_T1_DQS_AD7N_35 | io | FT_GPIO0 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | J5 | IO_L10P_T1_AD15P_35 | io | FT_DATA23 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | H5 | IO_L10N_T1_AD15N_35 | io | FT_DATA25 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | H3 | IO_L11P_T1_SRCC_35 | io | FT_DATA20 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | G3 | IO_L11N_T1_SRCC_35 | io | FT_RXF_N | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | H4 | IO_L12P_T1_MRCC_35 | io | CLK100_DDR | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | G4 | IO_L12N_T1_MRCC_35 | io | - | ? |  | nc |
| U28 | K4 | IO_L13P_T2_MRCC_35 | io | FT_CLK | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | J4 | IO_L13N_T2_MRCC_35 | io | FT_SIWU_N | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | L3 | IO_L14P_T2_SRCC_35 | io | FT_DATA13 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | K3 | IO_L14N_T2_SRCC_35 | io | FT_WAKEUP_N | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | M1 | IO_L15P_T2_DQS_35 | io | FT_DATA4 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | L1 | IO_L15N_T2_DQS_35 | io | FT_DATA8 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | M3 | IO_L16P_T2_35 | io | FT_DATA11 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | M2 | IO_L16N_T2_35 | io | FT_DATA7 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | K6 | IO_L17P_T2_35 | io | FT_TXE_N | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | J6 | IO_L17N_T2_35 | io | FT_BE1 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | L5 | IO_L18P_T2_35 | io | FT_DATA18 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | L4 | IO_L18N_T2_35 | io | FT_RESET_N | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | N4 | IO_L19P_T3_35 | io | FT_DATA10 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | N3 | IO_L19N_T3_VREF_35 | io | FT_DATA6 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | R1 | IO_L20P_T3_35 | io | FT_DATA0 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | P1 | IO_L20N_T3_35 | io | FT_DATA1 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | P5 | IO_L21P_T3_DQS_35 | io | FT_DATA9 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | P4 | IO_L21N_T3_DQS_35 | io | FT_DATA5 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | P2 | IO_L22P_T3_35 | io | FT_DATA2 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | N2 | IO_L22N_T3_35 | io | FT_DATA3 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | M6 | IO_L23P_T3_35 | io | FT_RD_N | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | M5 | IO_L23N_T3_35 | io | FT_DATA16 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | P6 | IO_L24P_T3_35 | io | - | ? |  | nc |
| U28 | N5 | IO_L24N_T3_35 | io | FT_GPIO1 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | L6 | IO_25_35 | io | FT_DATA21 | 0..3.38 | max 3.45 abs 3.8 | ok |
| U28 | B6 | MGTPTXP2_216 | nc | - | ? |  | nc |
| U28 | D7 | MGTPTXP3_216 | nc | - | ? |  | nc |
| U28 | B8 | MGTPRXP0_216 | ground | GND | 0 |  | ok |
| U28 | D9 | MGTPRXP3_216 | ground | GND | 0 |  | ok |
| U28 | B10 | MGTPRXP2_216 | ground | GND | 0 |  | ok |
| U28 | D11 | MGTPRXP1_216 | ground | GND | 0 |  | ok |
| U28 | F6 | MGTREFCLK0P_216 | nc | - | ? |  | nc |
| U28 | E6 | MGTREFCLK0N_216 | nc | - | ? |  | nc |
| U28 | F8 | MGTRREF_216 | ground | GND | 0 |  | ok |
| U28 | A6 | MGTPTXN2_216 | nc | - | ? |  | nc |
| U28 | C7 | MGTPTXN3_216 | nc | - | ? |  | nc |
| U28 | A8 | MGTPRXN0_216 | ground | GND | 0 |  | ok |
| U28 | C9 | MGTPRXN3_216 | ground | GND | 0 |  | ok |
| U28 | A10 | MGTPRXN2_216 | ground | GND | 0 |  | ok |
| U28 | C11 | MGTPRXN1_216 | ground | GND | 0 |  | ok |
| U28 | E10 | MGTREFCLK1N_216 | nc | - | ? |  | nc |
| U28 | F10 | MGTREFCLK1P_216 | nc | - | ? |  | nc |
| U28 | D5 | MGTPTXP1_216 | nc | - | ? |  | nc |
| U28 | C5 | MGTPTXN1_216 | nc | - | ? |  | nc |
| U28 | B4 | MGTPTXP0_216 | nc | - | ? |  | nc |
| U28 | A4 | MGTPTXN0_216 | nc | - | ? |  | nc |
| U28 | D6 | MGTAVCC | ground | GND | 0 |  | ok |
| U28 | D10 | MGTAVCC | ground | GND | 0 |  | ok |
| U28 | F7 | MGTAVCC | ground | GND | 0 |  | ok |
| U28 | F9 | MGTAVCC | ground | GND | 0 |  | ok |
| U28 | E8 | MGTAVCC | ground | GND | 0 |  | ok |
| U28 | B5 | MGTAVTT | ground | GND | 0 |  | ok |
| U28 | B7 | MGTAVTT | ground | GND | 0 |  | ok |
| U28 | B9 | MGTAVTT | ground | GND | 0 |  | ok |
| U28 | B11 | MGTAVTT | ground | GND | 0 |  | ok |
| U28 | C4 | MGTAVTT | ground | GND | 0 |  | ok |
| U28 | C8 | MGTAVTT | ground | GND | 0 |  | ok |
| U28 | D8 | GND | ground | GND | 0 |  | ok |
| U28 | A2 | GND | ground | GND | 0 |  | ok |
| U28 | A3 | GND | ground | GND | 0 |  | ok |
| U28 | A5 | GND | ground | GND | 0 |  | ok |
| U28 | A7 | GND | ground | GND | 0 |  | ok |
| U28 | A9 | GND | ground | GND | 0 |  | ok |
| U28 | A11 | GND | ground | GND | 0 |  | ok |
| U28 | A12 | GND | ground | GND | 0 |  | ok |
| U28 | A22 | GND | ground | GND | 0 |  | ok |
| U28 | AA2 | GND | ground | GND | 0 |  | ok |
| U28 | AA12 | GND | ground | GND | 0 |  | ok |
| U28 | AA22 | GND | ground | GND | 0 |  | ok |
| U28 | AB9 | GND | ground | GND | 0 |  | ok |
| U28 | AB19 | GND | ground | GND | 0 |  | ok |
| U28 | B3 | GND | ground | GND | 0 |  | ok |
| U28 | B12 | GND | ground | GND | 0 |  | ok |
| U28 | B19 | GND | ground | GND | 0 |  | ok |
| U28 | C3 | GND | ground | GND | 0 |  | ok |
| U28 | C6 | GND | ground | GND | 0 |  | ok |
| U28 | C10 | GND | ground | GND | 0 |  | ok |
| U28 | C12 | GND | ground | GND | 0 |  | ok |
| U28 | C16 | GND | ground | GND | 0 |  | ok |
| U28 | D3 | GND | ground | GND | 0 |  | ok |
| U28 | D4 | GND | ground | GND | 0 |  | ok |
| U28 | D12 | GND | ground | GND | 0 |  | ok |
| U28 | D13 | GND | ground | GND | 0 |  | ok |
| U28 | E4 | GND | ground | GND | 0 |  | ok |
| U28 | E5 | GND | ground | GND | 0 |  | ok |
| U28 | E7 | GND | ground | GND | 0 |  | ok |
| U28 | E9 | GND | ground | GND | 0 |  | ok |
| U28 | E11 | GND | ground | GND | 0 |  | ok |
| U28 | E20 | GND | ground | GND | 0 |  | ok |
| U28 | F5 | GND | ground | GND | 0 |  | ok |
| U28 | F11 | GND | ground | GND | 0 |  | ok |
| U28 | F17 | GND | ground | GND | 0 |  | ok |
| U28 | G5 | GND | ground | GND | 0 |  | ok |
| U28 | G6 | GND | ground | GND | 0 |  | ok |
| U28 | G7 | GND | ground | GND | 0 |  | ok |
| U28 | G8 | GND | ground | GND | 0 |  | ok |
| U28 | G9 | GND | ground | GND | 0 |  | ok |
| U28 | G10 | GND | ground | GND | 0 |  | ok |
| U28 | G12 | GND | ground | GND | 0 |  | ok |
| U28 | G14 | GND | ground | GND | 0 |  | ok |
| U28 | H1 | GND | ground | GND | 0 |  | ok |
| U28 | H7 | GND | ground | GND | 0 |  | ok |
| U28 | H9 | GND | ground | GND | 0 |  | ok |
| U28 | H11 | GND | ground | GND | 0 |  | ok |
| U28 | H21 | GND | ground | GND | 0 |  | ok |
| U28 | J8 | GND | ground | GND | 0 |  | ok |
| U28 | J10 | GND | ground | GND | 0 |  | ok |
| U28 | J12 | GND | ground | GND | 0 |  | ok |
| U28 | J18 | GND | ground | GND | 0 |  | ok |
| U28 | K5 | GND | ground | GND | 0 |  | ok |
| U28 | K7 | GND | ground | GND | 0 |  | ok |
| U28 | K11 | GND | ground | GND | 0 |  | ok |
| U28 | K15 | GND | ground | GND | 0 |  | ok |
| U28 | L2 | GND | ground | GND | 0 |  | ok |
| U28 | L8 | GND | ground | GND | 0 |  | ok |
| U28 | L22 | GND | ground | GND | 0 |  | ok |
| U28 | M7 | GND | ground | GND | 0 |  | ok |
| U28 | M11 | GND | ground | GND | 0 |  | ok |
| U28 | M19 | GND | ground | GND | 0 |  | ok |
| U28 | N6 | GND | ground | GND | 0 |  | ok |
| U28 | N8 | GND | ground | GND | 0 |  | ok |
| U28 | N16 | GND | ground | GND | 0 |  | ok |
| U28 | P3 | GND | ground | GND | 0 |  | ok |
| U28 | P7 | GND | ground | GND | 0 |  | ok |
| U28 | P9 | GND | ground | GND | 0 |  | ok |
| U28 | P11 | GND | ground | GND | 0 |  | ok |
| U28 | P13 | GND | ground | GND | 0 |  | ok |
| U28 | R8 | GND | ground | GND | 0 |  | ok |
| U28 | R10 | GND | ground | GND | 0 |  | ok |
| U28 | R12 | GND | ground | GND | 0 |  | ok |
| U28 | R20 | GND | ground | GND | 0 |  | ok |
| U28 | T7 | GND | ground | GND | 0 |  | ok |
| U28 | T9 | GND | ground | GND | 0 |  | ok |
| U28 | T11 | GND | ground | GND | 0 |  | ok |
| U28 | T17 | GND | ground | GND | 0 |  | ok |
| U28 | U4 | GND | ground | GND | 0 |  | ok |
| U28 | U14 | GND | ground | GND | 0 |  | ok |
| U28 | V1 | GND | ground | GND | 0 |  | ok |
| U28 | V11 | GND | ground | GND | 0 |  | ok |
| U28 | V21 | GND | ground | GND | 0 |  | ok |
| U28 | W8 | GND | ground | GND | 0 |  | ok |
| U28 | W18 | GND | ground | GND | 0 |  | ok |
| U28 | Y5 | GND | ground | GND | 0 |  | ok |
| U28 | Y15 | GND | ground | GND | 0 |  | ok |
| U28 | H8 | VCCINT | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U28 | H10 | VCCINT | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U28 | J7 | VCCINT | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U28 | J9 | VCCINT | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U28 | K8 | VCCINT | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U28 | L7 | VCCINT | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U28 | M8 | VCCINT | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U28 | N7 | VCCINT | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U28 | P8 | VCCINT | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U28 | P10 | VCCINT | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U28 | R7 | VCCINT | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U28 | R9 | VCCINT | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U28 | T8 | VCCINT | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U28 | T10 | VCCINT | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U28 | H12 | VCCAUX | supply | 1V8_FPGA | 1.77..1.84 | min 1.71 max 1.89 abs 2 | ok |
| U28 | K12 | VCCAUX | supply | 1V8_FPGA | 1.77..1.84 | min 1.71 max 1.89 abs 2 | ok |
| U28 | M12 | VCCAUX | supply | 1V8_FPGA | 1.77..1.84 | min 1.71 max 1.89 abs 2 | ok |
| U28 | P12 | VCCAUX | supply | 1V8_FPGA | 1.77..1.84 | min 1.71 max 1.89 abs 2 | ok |
| U28 | R11 | VCCAUX | supply | 1V8_FPGA | 1.77..1.84 | min 1.71 max 1.89 abs 2 | ok |
| U28 | F12 | VCCO_0 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | T12 | VCCO_0 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | AA17 | VCCO_13 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | AB14 | VCCO_13 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | V16 | VCCO_13 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | W13 | VCCO_13 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | Y10 | VCCO_13 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | M14 | VCCO_14 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | P18 | VCCO_14 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | R15 | VCCO_14 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | T22 | VCCO_14 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | U19 | VCCO_14 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | Y20 | VCCO_14 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | G19 | VCCO_15 | supply | 2V5 | 2.45..2.55 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | H16 | VCCO_15 | supply | 2V5 | 2.45..2.55 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | J13 | VCCO_15 | supply | 2V5 | 2.45..2.55 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | K20 | VCCO_15 | supply | 2V5 | 2.45..2.55 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | L17 | VCCO_15 | supply | 2V5 | 2.45..2.55 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | N21 | VCCO_15 | supply | 2V5 | 2.45..2.55 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | A17 | VCCO_16 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | B14 | VCCO_16 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | C21 | VCCO_16 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | D18 | VCCO_16 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | E15 | VCCO_16 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | F22 | VCCO_16 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | AA7 | VCCO_34 | supply | 1V35 | 1.32..1.37 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | AB4 | VCCO_34 | supply | 1V35 | 1.32..1.37 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | R5 | VCCO_34 | supply | 1V35 | 1.32..1.37 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | T2 | VCCO_34 | supply | 1V35 | 1.32..1.37 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | V6 | VCCO_34 | supply | 1V35 | 1.32..1.37 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | W3 | VCCO_34 | supply | 1V35 | 1.32..1.37 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | C1 | VCCO_35 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | F2 | VCCO_35 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | H6 | VCCO_35 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | J3 | VCCO_35 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | M4 | VCCO_35 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | N1 | VCCO_35 | supply | 3V3 | 3.25..3.38 | min 1.14 max 3.46 abs 3.6 | ok |
| U28 | J11 | VCCBRAM | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U28 | L11 | VCCBRAM | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U28 | N11 | VCCBRAM | supply | 1V0_FPGA | 0.98..1.02 | min 0.95 max 1.05 abs 1.1 | ok |
| U29 | 1 | MODE/SYNC | input | 1V0_FPGA_MODE | 3.25..3.38 | max 6 abs 6.5 | ok |
| U29 | 2 | VIN | supply | 3V3 | 3.25..3.38 | min 2.75 max 6 abs 6.5 | ok |
| U29 | 3 | SW | passive | 1V0_FPGA_SW | 0.98..1.02 |  | ok |
| U29 | 4 | GND | ground | GND | 0 |  | ok |
| U29 | 5 | FB | analog | 1V0_FPGA_FB | 0..1.02 | abs 4 | ok |
| U29 | 6 | SS/TR | passive | 1V0_FPGA_SS | ? |  | ok |
| U29 | 7 | COMP/FSET | passive | 1V0_FPGA_FSET | 0 |  | ok |
| U29 | 8 | EN | input | 3V3 | 3.25..3.38 | max 6 abs 6.5 | ok |
| U29 | 9 | PG | output | 1V0_FPGA_PG | 3.25..3.38 |  | ok |
| U30 | 1 | VIN | supply | 3V3 | 3.25..3.38 | min 2.7 max 6 abs 6.5 | ok |
| U30 | 2 | EN | input | 1V0_FPGA_PG | 3.25..3.38 | max 6 abs 6.5 | ok |
| U30 | 3 | MODE/SYNC | input | 1V8_FPGA_MODE | 3.25..3.38 | max 6 abs 6.5 | ok |
| U30 | 4 | COMP/FSET | passive | 1V8_FPGA_FSET | 0 |  | ok |
| U30 | 5 | FB | analog | 1V8_FPGA_FB | 0..1.84 | abs 6.5 | ok |
| U30 | 6 | PG | output | 1V8_FPGA_PG | 3.25..3.38 |  | ok |
| U30 | 7 | SW | passive | 1V8_FPGA_SW | 1.77..1.84 |  | ok |
| U30 | 8 | GND | ground | GND | 0 |  | ok |
| U31 | 1 | VIN | supply | 3V3 | 3.25..3.38 | min 2.7 max 6 abs 6.5 | ok |
| U31 | 2 | EN | input | 1V8_FPGA_PG | 3.25..3.38 | max 6 abs 6.5 | ok |
| U31 | 3 | MODE/SYNC | input | 1V35_MODE | 3.25..3.38 | max 6 abs 6.5 | ok |
| U31 | 4 | COMP/FSET | passive | 1V35_FSET | 0 |  | ok |
| U31 | 5 | FB | analog | 1V35_FB | 0..1.37 | abs 6.5 | ok |
| U31 | 6 | PG | output | 1V35_PG | ? |  | ok |
| U31 | 7 | SW | passive | 1V35_SW | 1.32..1.37 |  | ok |
| U31 | 8 | GND | ground | GND | 0 |  | ok |
| U32 | 1 | VIN | supply | 3V3 | 3.25..3.38 | min 2.7 max 6 abs 6.5 | ok |
| U32 | 2 | EN | input | 1V8_FPGA_PG | 3.25..3.38 | max 6 abs 6.5 | ok |
| U32 | 3 | MODE/SYNC | input | 2V5_MODE | 3.25..3.38 | max 6 abs 6.5 | ok |
| U32 | 4 | COMP/FSET | passive | 2V5_FSET | 0 |  | ok |
| U32 | 5 | FB | analog | 2V5_FB | 0..2.55 | abs 6.5 | ok |
| U32 | 6 | PG | output | 2V5_PG | ? |  | ok |
| U32 | 7 | SW | passive | 2V5_SW | 2.45..2.55 |  | ok |
| U32 | 8 | GND | ground | GND | 0 |  | ok |
| U33 | 1 | /CS | input | FLASH_CS_N | 0..3.38 | max 3.65 abs 3.65 | ok |
| U33 | 2 | DO/IO1 | io | FLASH_D1 | 0..3.38 | max 3.65 abs 3.65 | ok |
| U33 | 3 | /WP/IO2 | io | FLASH_D2 | 0..3.38 | max 3.65 abs 3.65 | ok |
| U33 | 4 | GND | ground | GND | 0 |  | ok |
| U33 | 5 | DI/IO0 | io | FLASH_D0 | 0..3.38 | max 3.65 abs 3.65 | ok |
| U33 | 6 | CLK | input | FPGA_CCLK | 0..3.38 | max 3.65 abs 3.65 | ok |
| U33 | 7 | /HOLD/IO3 | io | FLASH_D3 | 0..3.38 | max 3.65 abs 3.65 | ok |
| U33 | 8 | VCC | supply | 3V3 | 3.25..3.38 | min 3 max 3.6 abs 4.6 | ok |
| U34 | A1 | VDDQ | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | A2 | DQ13 | io | DDR_DQ13 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | A3 | DQ15 | io | DDR_DQ15 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | A7 | DQ12 | io | DDR_DQ12 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | A8 | VDDQ | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | A9 | VSS | ground | GND | 0 |  | ok |
| U34 | B1 | VSSQ | ground | GND | 0 |  | ok |
| U34 | B2 | VDD | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | B3 | VSS | ground | GND | 0 |  | ok |
| U34 | B7 | UDQS# | io | DDR_DQS1_N | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | B8 | DQ14 | io | DDR_DQ14 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | B9 | VSSQ | ground | GND | 0 |  | ok |
| U34 | C1 | VDDQ | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | C2 | DQ11 | io | DDR_DQ11 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | C3 | DQ9 | io | DDR_DQ9 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | C7 | UDQS | io | DDR_DQS1_P | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | C8 | DQ10 | io | DDR_DQ10 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | C9 | VDDQ | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | D1 | VSSQ | ground | GND | 0 |  | ok |
| U34 | D2 | VDDQ | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | D3 | UDM | input | DDR_DM1 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | D7 | DQ8 | io | DDR_DQ8 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | D8 | VSSQ | ground | GND | 0 |  | ok |
| U34 | D9 | VDD | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | E1 | VSS | ground | GND | 0 |  | ok |
| U34 | E2 | VSSQ | ground | GND | 0 |  | ok |
| U34 | E3 | DQ0 | io | DDR_DQ0 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | E7 | LDM | input | DDR_DM0 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | E8 | VSSQ | ground | GND | 0 |  | ok |
| U34 | E9 | VDDQ | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | F1 | VDDQ | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | F2 | DQ2 | io | DDR_DQ2 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | F3 | LDQS | io | DDR_DQS0_P | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | F7 | DQ1 | io | DDR_DQ1 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | F8 | DQ3 | io | DDR_DQ3 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | F9 | VSSQ | ground | GND | 0 |  | ok |
| U34 | G1 | VSSQ | ground | GND | 0 |  | ok |
| U34 | G2 | DQ6 | io | DDR_DQ6 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | G3 | LDQS# | io | DDR_DQS0_N | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | G7 | VDD | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | G8 | VSS | ground | GND | 0 |  | ok |
| U34 | G9 | VSSQ | ground | GND | 0 |  | ok |
| U34 | H1 | VREFDQ | analog | DDR_VREF | 0..1.37 | max 0.672 abs 1.98 | ERROR |
| U34 | H2 | VDDQ | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | H3 | DQ4 | io | DDR_DQ4 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | H7 | DQ7 | io | DDR_DQ7 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | H8 | DQ5 | io | DDR_DQ5 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | H9 | VDDQ | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | J1 | NC_J1 | nc | - | ? |  | nc |
| U34 | J2 | VSS | ground | GND | 0 |  | ok |
| U34 | J3 | RAS# | input | DDR_RAS_N | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | J7 | CK | input | DDR_CK_P | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | J8 | VSS | ground | GND | 0 |  | ok |
| U34 | J9 | NC_J9 | nc | - | ? |  | nc |
| U34 | K1 | ODT | input | DDR_ODT | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | K2 | VDD | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | K3 | CAS# | input | DDR_CAS_N | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | K7 | CK# | input | DDR_CK_N | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | K8 | VDD | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | K9 | CKE | input | DDR_CKE | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | L1 | NC_L1 | nc | - | ? |  | nc |
| U34 | L2 | CS# | input | DDR_CS_N | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | L3 | WE# | input | DDR_WE_N | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | L7 | A10/AP | input | DDR_A10 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | L8 | ZQ | passive | DDR_ZQ | 0 |  | ok |
| U34 | L9 | NC_L9 | nc | - | ? |  | nc |
| U34 | M1 | VSS | ground | GND | 0 |  | ok |
| U34 | M2 | BA0 | input | DDR_BA0 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | M3 | BA2 | input | DDR_BA2 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | M7 | NC_M7 | nc | - | ? |  | nc |
| U34 | M8 | VREFCA | analog | DDR_VREF | 0..1.37 | max 0.672 abs 1.98 | ERROR |
| U34 | M9 | VSS | ground | GND | 0 |  | ok |
| U34 | N1 | VDD | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | N2 | A3 | input | DDR_A3 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | N3 | A0 | input | DDR_A0 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | N7 | A12/BC# | input | DDR_A12 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | N8 | BA1 | input | DDR_BA1 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | N9 | VDD | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | P1 | VSS | ground | GND | 0 |  | ok |
| U34 | P2 | A5 | input | DDR_A5 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | P3 | A2 | input | DDR_A2 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | P7 | A1 | input | DDR_A1 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | P8 | A4 | input | DDR_A4 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | P9 | VSS | ground | GND | 0 |  | ok |
| U34 | R1 | VDD | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | R2 | A7 | input | DDR_A7 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | R3 | A9 | input | DDR_A9 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | R7 | A11 | input | DDR_A11 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | R8 | A6 | input | DDR_A6 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | R9 | VDD | supply | 1V35 | 1.32..1.37 | min 1.28 max 1.45 abs 1.98 | ok |
| U34 | T1 | VSS | ground | GND | 0 |  | ok |
| U34 | T2 | RESET# | input | DDR_RESET_N | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | T3 | A13 | input | DDR_A13 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | T7 | NC_T7 | nc | - | ? |  | nc |
| U34 | T8 | A8 | input | DDR_A8 | 0..1.37 | max 1.32 abs 1.98 | ok |
| U34 | T9 | VSS | ground | GND | 0 |  | ok |
| U35 | 1 | GND | ground | GND | 0 |  | ok |
| U35 | 2 | AVDD | supply | FT_AVDD | 0.9..1.1 | min 0.9 max 1.1 abs 1.4 | ok |
| U35 | 3 | VD10 | supply | FT_VD10 | 0.9..1.1 | min 0.9 max 1.1 abs 1.4 | ok |
| U35 | 4 | BE_0 | io | FT_BE0 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 5 | BE_1 | io | FT_BE1 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 6 | BE_2 | io | FT_BE2 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 7 | BE_3 | io | FT_BE3 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 8 | TXE_N | output | FT_TXE_N | 0..3.38 |  | ok |
| U35 | 9 | RXF_N | output | FT_RXF_N | 0..3.38 |  | ok |
| U35 | 10 | SIWU_N | input | FT_SIWU_N | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 11 | WR_N | input | FT_WR_N | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 12 | RD_N | input | FT_RD_N | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 13 | OE_N | input | FT_OE_N | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 14 | VCCIO | supply | 3V3 | 3.25..3.38 | min 3 max 3.6 abs 4 | ok |
| U35 | 15 | RESET_N | input | FT_RESET_N | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 16 | WAKEUP_N | io | FT_WAKEUP_N | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 17 | GPIO0 | io | FT_GPIO0 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 18 | GPIO1 | io | FT_GPIO1 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 19 | RESERVE | nc | - | ? |  | nc |
| U35 | 20 | VCC33 | supply | 3V3 | 3.25..3.38 | min 3 max 3.6 abs 4.6 | ok |
| U35 | 21 | XI | passive | FT_XI | ? |  | ok |
| U35 | 22 | XO | passive | FT_XO | ? |  | ok |
| U35 | 23 | DP | io | USB_DP | ? |  | ? |
| U35 | 24 | VCC33 | supply | 3V3 | 3.25..3.38 | min 3 max 3.6 abs 4.6 | ok |
| U35 | 25 | DM | io | USB_DM | ? |  | ? |
| U35 | 26 | GND | ground | GND | 0 |  | ok |
| U35 | 27 | RREF | passive | FT_RREF | 0 |  | ok |
| U35 | 28 | VDDA | supply | 3V3 | 3.25..3.38 | min 3 max 3.6 abs 4.6 | ok |
| U35 | 29 | GND | ground | GND | 0 |  | ok |
| U35 | 30 | VD10 | supply | FT_VD10 | 0.9..1.1 | min 0.9 max 1.1 abs 1.4 | ok |
| U35 | 31 | TODN | output | FT_TX_N | ? |  | ok |
| U35 | 32 | TODP | output | FT_TX_P | ? |  | ok |
| U35 | 33 | VD10 | supply | FT_VD10 | 0.9..1.1 | min 0.9 max 1.1 abs 1.4 | ok |
| U35 | 34 | RIDN | input | SS_RX_N | ? |  | ? |
| U35 | 35 | RIDP | input | SS_RX_P | ? |  | ? |
| U35 | 36 | GND | ground | GND | 0 |  | ok |
| U35 | 37 | VBUS | input | FT_VBUS | 0..3.38 |  | ok |
| U35 | 38 | VCC33 | supply | 3V3 | 3.25..3.38 | min 3 max 3.6 abs 4.6 | ok |
| U35 | 39 | DV10 | supply_out | FT_VD10 | 0.9..1.1 |  | ok |
| U35 | 40 | DATA_0 | io | FT_DATA0 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 41 | DATA_1 | io | FT_DATA1 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 42 | DATA_2 | io | FT_DATA2 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 43 | DATA_3 | io | FT_DATA3 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 44 | DATA_4 | io | FT_DATA4 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 45 | DATA_5 | io | FT_DATA5 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 46 | DATA_6 | io | FT_DATA6 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 47 | DATA_7 | io | FT_DATA7 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 48 | VD10 | supply | FT_VD10 | 0.9..1.1 | min 0.9 max 1.1 abs 1.4 | ok |
| U35 | 49 | VCCIO | supply | 3V3 | 3.25..3.38 | min 3 max 3.6 abs 4 | ok |
| U35 | 50 | DATA_8 | io | FT_DATA8 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 51 | DATA_9 | io | FT_DATA9 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 52 | DATA_10 | io | FT_DATA10 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 53 | DATA_11 | io | FT_DATA11 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 54 | DATA_12 | io | FT_DATA12 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 55 | DATA_13 | io | FT_DATA13 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 56 | DATA_14 | io | FT_DATA14 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 57 | DATA_15 | io | FT_DATA15 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 58 | CLK | output | FT_CLK | 0..3.38 |  | ok |
| U35 | 59 | VCCIO | supply | 3V3 | 3.25..3.38 | min 3 max 3.6 abs 4 | ok |
| U35 | 60 | DATA_16 | io | FT_DATA16 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 61 | DATA_17 | io | FT_DATA17 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 62 | DATA_18 | io | FT_DATA18 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 63 | DATA_19 | io | FT_DATA19 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 64 | DATA_20 | io | FT_DATA20 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 65 | DATA_21 | io | FT_DATA21 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 66 | DATA_22 | io | FT_DATA22 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 67 | DATA_23 | io | FT_DATA23 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 68 | VCCIO | supply | 3V3 | 3.25..3.38 | min 3 max 3.6 abs 4 | ok |
| U35 | 69 | DATA_24 | io | FT_DATA24 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 70 | DATA_25 | io | FT_DATA25 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 71 | DATA_26 | io | FT_DATA26 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 72 | DATA_27 | io | FT_DATA27 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 73 | DATA_28 | io | FT_DATA28 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 74 | DATA_29 | io | FT_DATA29 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 75 | DATA_30 | io | FT_DATA30 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 76 | DATA_31 | io | FT_DATA31 | 0..3.38 | max 3.75 abs 3.75 | ok |
| U35 | 77 | EP | ground | GND | 0 |  | ok |
| U36 | 1 | CC2 | io | C_CC2 | ? | max 5.5 abs 6 | ? |
| U36 | 2 | CC1 | io | C_CC1 | ? | max 5.5 abs 6 | ? |
| U36 | 3 | CURRENT_MODE | input | GND | 0 | max 4.92 abs 5.22 | ok |
| U36 | 4 | PORT | input | GND | 0 | max 4.92 abs 5.22 | ok |
| U36 | 5 | VBUS_DET | input | HD_VBUS_DET | 0 | max 4 abs 4 | ok |
| U36 | 6 | TXp | io | SS_TX_N | ? | max 2.5 abs 2.5 | ? |
| U36 | 7 | TXn | io | SS_TX_P | ? | max 2.5 abs 2.5 | ? |
| U36 | 8 | VCC33 | supply | HD_3V3 | 3.23..3.37 | min 3 max 3.6 abs 4 | ok |
| U36 | 9 | RXp | io | SS_RX_N | ? | max 2.5 abs 2.5 | ? |
| U36 | 10 | RXn | io | SS_RX_P | ? | max 2.5 abs 2.5 | ? |
| U36 | 11 | DIR | output | HD_DIR | 0..3.37 |  | ok |
| U36 | 12 | ENn_MUX | input | GND | 0 | max 3.23 abs 3.53 | ok |
| U36 | 13 | GND | ground | GND | 0 |  | ok |
| U36 | 14 | RX1n | io | C_RX1_P | ? | max 2.5 abs 2.5 | ? |
| U36 | 15 | RX1p | io | C_RX1_N | ? | max 2.5 abs 2.5 | ? |
| U36 | 16 | TX1n | io | C_TX1_P | ? | max 2.5 abs 2.5 | ? |
| U36 | 17 | TX1p | io | C_TX1_N | ? | max 2.5 abs 2.5 | ? |
| U36 | 18 | RX2n | io | C_RX2_N | ? | max 2.5 abs 2.5 | ? |
| U36 | 19 | RX2p | io | C_RX2_P | ? | max 2.5 abs 2.5 | ? |
| U36 | 20 | TX2n | io | C_TX2_N | ? | max 2.5 abs 2.5 | ? |
| U36 | 21 | TX2p | io | C_TX2_P | ? | max 2.5 abs 2.5 | ? |
| U36 | 22 | ADDR | input | - | ? |  | nc |
| U36 | 23 | INT_N/OUT3 | output | - | ? |  | nc |
| U36 | 24 | VCONN_FAULT_N | output | - | ? |  | nc |
| U36 | 25 | SDA/OUT1 | io | - | ? |  | nc |
| U36 | 26 | SCL/OUT2 | io | - | ? |  | nc |
| U36 | 27 | ID | output | - | ? |  | nc |
| U36 | 28 | GND | ground | GND | 0 |  | ok |
| U36 | 29 | ENn_CC | input | GND | 0 | max 4.92 abs 5.22 | ok |
| U36 | 30 | VDD5 | supply | 5V_RF | 4.92..5.12 | min 4.5 max 5.5 abs 6 | ok |
| U36 | 31 | EP | ground | GND | 0 |  | ok |
| U37 | 1 | IN | supply | 5V_RF | 4.92..5.12 | min 2.2 max 5.5 abs 6 | ok |
| U37 | 2 | GND | ground | GND | 0 |  | ok |
| U37 | 3 | EN | input | HD_LDO_EN | 4.92..5.12 | min 0 max 5.5 abs 6 | ok |
| U37 | 4 | N/C | nc | - | ? |  | nc |
| U37 | 5 | OUT | supply_out | HD_3V3 | 3.23..3.37 |  | ok |
| U38 | 1 | D1+ | bus | C_RX1_N | ? |  | ok |
| U38 | 2 | D1- | bus | C_RX1_P | ? |  | ok |
| U38 | 3 | GND | ground | GND | 0 |  | ok |
| U38 | 4 | D2+ | bus | C_TX1_N | ? |  | ok |
| U38 | 5 | D2- | bus | C_TX1_P | ? |  | ok |
| U38 | 6 | D2-_T | passive | C_TX1_P | ? |  | ok |
| U38 | 7 | D2+_T | passive | C_TX1_N | ? |  | ok |
| U38 | 8 | GND | ground | GND | 0 |  | ok |
| U38 | 9 | D1-_T | passive | - | ? |  | nc |
| U38 | 10 | D1+_T | passive | - | ? |  | nc |
| U39 | 1 | D1+ | bus | C_TX2_P | ? |  | ok |
| U39 | 2 | D1- | bus | C_TX2_N | ? |  | ok |
| U39 | 3 | GND | ground | GND | 0 |  | ok |
| U39 | 4 | D2+ | bus | C_RX2_P | ? |  | ok |
| U39 | 5 | D2- | bus | C_RX2_N | ? |  | ok |
| U39 | 6 | D2-_T | passive | C_RX2_N | ? |  | ok |
| U39 | 7 | D2+_T | passive | C_RX2_P | ? |  | ok |
| U39 | 8 | GND | ground | GND | 0 |  | ok |
| U39 | 9 | D1-_T | passive | - | ? |  | nc |
| U39 | 10 | D1+_T | passive | - | ? |  | nc |
| U40 | 1 | D1+ | bus | USB_DP | ? |  | ok |
| U40 | 2 | D1- | bus | USB_DM | ? |  | ok |
| U40 | 3 | GND | ground | GND | 0 |  | ok |
| U40 | 4 | D2+ | bus | C_CC1 | ? |  | ok |
| U40 | 5 | D2- | bus | C_CC2 | ? |  | ok |
| U40 | 6 | D2-_T | passive | - | ? |  | nc |
| U40 | 7 | D2+_T | passive | - | ? |  | nc |
| U40 | 8 | GND | ground | GND | 0 |  | ok |
| U40 | 9 | D1-_T | passive | - | ? |  | nc |
| U40 | 10 | D1+_T | passive | - | ? |  | nc |
| U41 | 1 | SDO/SA0 | io | IMU_MISO | 0..3.38 | max 3.25 abs 3.55 | ok |
| U41 | 2 | RES | input | GND | 0 | max 3.25 abs 3.55 | ok |
| U41 | 3 | RES | input | GND | 0 | max 3.25 abs 3.55 | ok |
| U41 | 4 | INT1 | output | IMU_INT1 | 0..3.38 |  | ok |
| U41 | 5 | Vdd_IO | supply | 3V3 | 3.25..3.38 | min 1.62 max 3.6 abs 4.8 | ok |
| U41 | 6 | NC | nc | - | ? |  | nc |
| U41 | 7 | GND | ground | GND | 0 |  | ok |
| U41 | 8 | Vdd | supply | 3V3 | 3.25..3.38 | min 1.71 max 3.6 abs 4.8 | ok |
| U41 | 9 | INT2 | output | IMU_INT2 | 0..3.38 |  | ok |
| U41 | 10 | NC | nc | - | ? |  | nc |
| U41 | 11 | NC | nc | - | ? |  | nc |
| U41 | 12 | CS | input | IMU_CS_N | 0..3.38 | max 3.25 abs 3.55 | ok |
| U41 | 13 | SCL | input | IMU_SCK | 0..3.38 | max 3.25 abs 3.55 | ok |
| U41 | 14 | SDA | io | IMU_MOSI | 0..3.38 | max 3.25 abs 3.55 | ok |
| U42 | 1 | IN | supply | 3V3 | 3.25..3.38 | min 2.2 max 5.5 abs 6 | ok |
| U42 | 2 | GND | ground | GND | 0 |  | ok |
| U42 | 3 | EN | input | CAM_PWR_EN | 0..3.38 | min 0 max 5.5 abs 6 | ok |
| U42 | 4 | N/C | nc | - | ? |  | nc |
| U42 | 5 | OUT | supply_out | CAM_2V8 | 2.74..2.86 |  | ok |
| U43 | 1 | IN | supply | 3V3 | 3.25..3.38 | min 2.2 max 5.5 abs 6 | ok |
| U43 | 2 | GND | ground | GND | 0 |  | ok |
| U43 | 3 | EN | input | CAM_2V8 | 2.74..2.86 | min 0 max 5.5 abs 6 | ok |
| U43 | 4 | N/C | nc | - | ? |  | nc |
| U43 | 5 | OUT | supply_out | CAM_1V5 | 1.46..1.54 |  | ok |
| U44 | 1 | MDC | input | ETH_MDC | 0..3.38 | max 3.55 | ok |
| U44 | 2 | INT_N | io | ETH_INT_N | 0..3.38 |  | ok |
| U44 | 3 | RESET_N | input | ETH_RESET_N | 0..3.38 | max 3.55 | ok |
| U44 | 4 | XO | passive | PHY_XO | ? |  | ok |
| U44 | 5 | XI | passive | PHY_XI | ? |  | ok |
| U44 | 6 | LED_1 | io | - | ? |  | nc |
| U44 | 7 | VSLEEP | supply | 3V3 | 3.25..3.38 | min 3 max 3.6 | ok |
| U44 | 8 | WAKE | input | 3V3 | 3.25..3.38 |  | ok |
| U44 | 9 | PIN_9 | passive | PHY_P21 | ? |  | ok |
| U44 | 10 | INH | output | - | ? |  | nc |
| U44 | 11 | VDDA | supply | 3V3 | 3.25..3.38 | min 3 max 3.6 | ok |
| U44 | 12 | TRD_P | bus | PHY_TRD_P | ? |  | ok |
| U44 | 13 | TRD_M | bus | PHY_TRD_M | ? |  | ok |
| U44 | 14 | RX_ER | output | - | ? |  | nc |
| U44 | 15 | CRS_DV | output | PHY_CRS_DV | 0..3.38 |  | ok |
| U44 | 16 | CLKOUT | output | - | ? |  | nc |
| U44 | 17 | GND_ESC | ground | GND | 0 |  | ok |
| U44 | 18 | GND_ESC | ground | GND | 0 |  | ok |
| U44 | 19 | DNC | nc | - | ? |  | nc |
| U44 | 20 | DNC | nc | - | ? |  | nc |
| U44 | 21 | PIN_21 | passive | PHY_P21 | ? |  | ok |
| U44 | 22 | VDDMAC | supply | PHY_VDDIO | 3.25..3.38 | min 3 max 3.6 | ok |
| U44 | 23 | RX_D3 | output | PHY_REFCLK | 0..3.38 |  | ok |
| U44 | 24 | RX_D2 | output | - | ? |  | nc |
| U44 | 25 | RX_D1 | output | PHY_RXD1 | 0..3.38 |  | ok |
| U44 | 26 | RX_D0 | output | PHY_RXD0 | 0..3.38 |  | ok |
| U44 | 27 | RX_CLK | output | - | ? |  | nc |
| U44 | 28 | TX_CLK | io | - | ? |  | nc |
| U44 | 29 | TX_EN | input | PHY_TX_EN | 0..3.38 | max 3.55 | ok |
| U44 | 30 | TX_D3 | input | - | ? |  | nc |
| U44 | 31 | TX_D2 | input | - | ? |  | nc |
| U44 | 32 | TX_D1 | input | PHY_TXD1 | 0..3.38 | max 3.55 | ok |
| U44 | 33 | TX_D0 | input | PHY_TXD0 | 0..3.38 | max 3.55 | ok |
| U44 | 34 | VDDIO | supply | PHY_VDDIO | 3.25..3.38 | min 3 max 3.6 | ok |
| U44 | 35 | LED_0 | io | - | ? |  | nc |
| U44 | 36 | MDIO | io | ETH_MDIO | 0..3.38 |  | ok |
| U44 | 37 | GND | ground | GND | 0 |  | ok |
| U45 | 1 | TXD | input | CAN_TX | 0..3.38 | max 6 abs 6 | ok |
| U45 | 2 | GND | ground | GND | 0 |  | ok |
| U45 | 3 | VCC | supply | 3V3 | 3.25..3.38 | min 3 max 3.6 abs 6 | ok |
| U45 | 4 | RXD | output | CAN_RX | 0..3.38 |  | ok |
| U45 | 5 | SHDN | input | GND | 0 | max 6 abs 6 | ok |
| U45 | 6 | CANL | bus | CAN_L | ? |  | ok |
| U45 | 7 | CANH | bus | CAN_H | ? |  | ok |
| U45 | 8 | STB | input | GND | 0 | max 6 abs 6 | ok |
| U46 | 1 | NC | nc | - | ? |  | nc |
| U46 | 2 | A | input | FT_VBUS_DIV | 0 | min 0 max 5.5 abs 7 | ok |
| U46 | 3 | GND | ground | GND | 0 |  | ok |
| U46 | 4 | Y | output | FT_VBUS | 0..3.38 |  | ok |
| U46 | 5 | VCC | supply | 3V3 | 3.25..3.38 | min 1.6 max 5.5 abs 7 | ok |
| U47 | 1 | NC | nc | - | ? |  | nc |
| U47 | 2 | A | input | CLK40_1_BUF | 0..1.84 | min 0 max 5.5 abs 6.5 | ok |
| U47 | 3 | GND | ground | GND | 0 |  | ok |
| U47 | 4 | Y | output | CLK40_1_SRC | 0..1.84 |  | ok |
| U47 | 5 | VCC | supply | CLKBUF_1V8 | 1.76..1.84 | min 1.65 max 5.5 abs 6.5 | ok |
| U48 | 1 | NC | nc | - | ? |  | nc |
| U48 | 2 | A | input | CLK40_2_BUF | 0..1.84 | min 0 max 5.5 abs 6.5 | ok |
| U48 | 3 | GND | ground | GND | 0 |  | ok |
| U48 | 4 | Y | output | CLK40_2_SRC | 0..1.84 |  | ok |
| U48 | 5 | VCC | supply | CLKBUF_1V8 | 1.76..1.84 | min 1.65 max 5.5 abs 6.5 | ok |
| U49 | 1 | NC | nc | - | ? |  | nc |
| U49 | 2 | A | input | CLK40_3_BUF | 0..1.84 | min 0 max 5.5 abs 6.5 | ok |
| U49 | 3 | GND | ground | GND | 0 |  | ok |
| U49 | 4 | Y | output | CLK40_3_SRC | 0..1.84 |  | ok |
| U49 | 5 | VCC | supply | CLKBUF_1V8 | 1.76..1.84 | min 1.65 max 5.5 abs 6.5 | ok |
| U50 | 1 | NC | nc | - | ? |  | nc |
| U50 | 2 | A | input | CLK40_4_BUF | 0..1.84 | min 0 max 5.5 abs 6.5 | ok |
| U50 | 3 | GND | ground | GND | 0 |  | ok |
| U50 | 4 | Y | output | CLK40_4_SRC | 0..1.84 |  | ok |
| U50 | 5 | VCC | supply | CLKBUF_1V8 | 1.76..1.84 | min 1.65 max 5.5 abs 6.5 | ok |
| X1 | 1 | ST | input | OSC_ST | 1.76..1.84 | max 1.76 | ok |
| X1 | 2 | GND | ground | GND | 0 |  | ok |
| X1 | 3 | OUT | output | OSC_OUT | 0..1.84 |  | ok |
| X1 | 4 | VCC | supply | OSC_1V8 | 1.76..1.84 | min 1.6 max 3.6 | ok |
| X2 | 1 | OE | input | 3V3 | 3.25..3.38 | max 3.38 | ok |
| X2 | 2 | GND | ground | GND | 0 |  | ok |
| X2 | 3 | OUT | output | CLK100_DDR | 0..3.38 |  | ok |
| X2 | 4 | VDD | supply | 3V3 | 3.25..3.38 | min 2.97 max 3.63 | ok |
| Y1 | 1 | X1 | passive | FT_XI | ? |  | ok |
| Y1 | 2 | GND | ground | GND | 0 |  | ok |
| Y1 | 3 | X2 | passive | FT_XO | ? |  | ok |
| Y1 | 4 | GND | ground | GND | 0 |  | ok |
| Y2 | 1 | X1 | passive | PHY_XTAL1 | ? |  | ok |
| Y2 | 2 | GND | ground | GND | 0 |  | ok |
| Y2 | 3 | X2 | passive | PHY_XO | ? |  | ok |
| Y2 | 4 | GND | ground | GND | 0 |  | ok |

## Spec sources

- `examples/imaging-radar/specs/T520D227M010ATE025.yaml` (T520D227M010ATE025): research/T520D337M006ATE015.pdf (sha256 d15b307e74d9...), KEMET KO-CAP T52x/T530 polymer electrolytic capacitors, T2076_T52X-530 4/28/2017 (37 pp): ordering p.3, dimensions p.6, ratings table p.19, surge and reverse voltage p.24, construction p.28, marking p.30; LCSC C116743
- `examples/imaging-radar/specs/SMCJ24CA.yaml` (SMCJ24CA/TR13): research/SMCJ24CA_TR13.pdf (sha256 00cf7d9684b6...), BrightKing SMCJ series 1500 W TVS (rev. 21-Jul-14), LCSC - the same PDF as SMCJ24A's (C310039): one table row for SMCJ24A / SMCJ24CA
- `examples/imaging-radar/specs/KT-0603G.yaml` (KT-0603G): research/KT-0603G.pdf (sha256 770831ccd4b3...), Hubei KENTO KT-0603G green 0603 LED, spec for approval (LCSC C12624)
- `examples/imaging-radar/specs/SK56L.yaml` (SK56L_R1_00001): research/SK56L_R1_00001.pdf (sha256 5166b9154d35...), Panjit SK54L ~ SK56L, 5 A low-VF Schottky in SMC, March 21 2018 REV.07: ratings p.1, curves p.2; LCSC C294834
- `examples/imaging-radar/specs/B5819W.yaml` (B5819W SL): research/B5819W_SL.pdf (sha256 1a0fd53a8ed6...), CJ (Changjiang) B5817W - B5819W SOD-123 Schottky barrier diodes, D Mar 2015: ratings / EC p.1, curves p.2; LCSC C8598, JLC basic
- `examples/imaging-radar/specs/PESD2ETH1G.yaml` (PESD2ETH1G): research/pesd2eth1g.pdf (sha256 2cb6dbb29fef...), Dowo PESD2ETH1G Rev.M1.00 (2020-03-01), two-line bidirectional ESD for 100/1000BASE-T1, SOT-23 (LCSC C29779768)
- `examples/imaging-radar/specs/PESD2CANFD24V-T.yaml` (PESD2CANFD24V-T): research/pesd2canfd24v.pdf (sha256 ca36f3ab77f4...), Nexperia PESD2CANFD24V-T product data sheet (11 August 2020), SOT23 (LCSC C552486)
- `examples/imaging-radar/specs/1206TD-6AS.yaml` (1206TD-6AS): research/fuse_1206td.pdf (sha256 67b0c0e704a0...), 1206TD AS series time-delay thick-film chip fuses (document P0F0510110811001A), LCSC C2838921: ratings (p.1), dimensions and pad layout (p.2)
- `specs/parts/MountingHole-M2.5.yaml` (MountingHole_2.7mm_M2.5_Pad): plated M2.5 mounting hole (no part); CM5 standoff pattern (CM5 datasheet Fig. 4)
- `examples/imaging-radar/specs/2604-1106.yaml` (2604-1106): research/wago_2604-1106.pdf (sha256 dbd63023f937...), WAGO printview 2604-1106 (PCB terminal block, operating lever, 4 mm2, 5 mm, 6-pole): technical data p.2-3, photos p.4-5, current curve p.6, dimension drawing p.7
- `examples/imaging-radar/specs/105450-0101.yaml` (105450-0101): research/molex_105450-0101_sd.pdf (sha256 6b45d1c35803...), Molex SD-105450-001 rev A9, USB C TYPE REC TOP MOUNT SMT TAIL, product customer drawing (2 sheets): part table and body (p.1), recommended PCB layout and pin assignment (p.2); downloaded by Max, JLC C134092
- `examples/imaging-radar/specs/FTSH-112-01-L-DV-K-P-TR.yaml` (FTSH-112-01-L-DV-K-P-TR): research/FTSH-112-01-L-DV-K-P-TR.pdf (sha256 46a8b68541be...), Samtec FTSH-1XX-XX-XXX-DV-XXX-XXX-X-XX drawing, rev FV (5 sheets): -K keying option FIG 2 sheet 2, -P pick & place pad / -TR sheet 4
- `examples/imaging-radar/specs/AFC01-S24FCA-00.yaml` (AFC01-S24FCA-00): research/AFC01-S24FCA-00.pdf (sha256 3941136ecac7...), Shenzhen Jushuo AFC01-S**FCA-00 specification for approval (2024-05-18, 10 pages): p.1 cover, p.2 customer drawing (an image), p.4 - 7 product specification
- `examples/imaging-radar/specs/DLW43MH201XK2L.yaml` (DLW43MH201XK2L): research/dlw43mh201xk2l.pdf (sha256 d5caed494bd6...), Murata JEFL243C-9118C-01 DLW43MH reference specification (AEC-Q200): rating p.1, land p.7 (LCSC C123086)
- `examples/imaging-radar/specs/CSD18532Q5B.yaml` (CSD18532Q5B): research/csd18532q5b.pdf (sha256 19ae6322b0c7...), TI SLPS322E CSD18532Q5B 60 V N-channel NexFET (Nov 2012, revised 2026): abs max + pinout (p.1), EC + thermal (p.3)
- `specs/parts/TestPad.yaml` (TestPoint_Pad_D1.0mm): bare copper test pad (no part)
- `examples/imaging-radar/specs/LM74700-Q1.yaml` (LM74700QDBVRQ1): research/lm74700_q1.pdf (sha256 e16b3a8c0023...), TI SNOSD17G LM74700-Q1 ideal diode controller (Oct 2017, revised Dec 2020): Table 5-1 DBV pins (p.3), 6.1 abs max + 6.3 ROC (p.5), 6.4 thermal + 6.5 EC (p.6)
- `examples/imaging-radar/specs/LM61460.yaml` (LM61460AANRJRR): research/lm61460.pdf (sha256 2c8a0bf340c7...), TI SNVSBD5D LM61460 (May 2019, revised July 2022): Table 6-1 pins (p.3), 7.1 abs max + 7.2 ROC (p.4), 7.3 thermal (p.5), EC (p.5-7), FB reference (p.19)
- `examples/imaging-radar/specs/LP5907-1.8.yaml` (LP5907MFX-1.8/NOPB): research/lp5907.pdf (sha256 f5deda2f0cd6...), TI SNVS798Q LP5907 (Apr 2012, rev. Jul 2025): Table 4-2 pins SOT-23 (p.3), 5.1 abs max + 5.3 ROC (p.4), 5.4 thermal + 5.5 EC (p.5)
- `examples/imaging-radar/specs/LMK1C1106.yaml` (LMK1C1106PWR): research/lmk1c110x.pdf (sha256 701ff91085c9...), TI SNAS814A LMK1C1106/1108 1.8/2.5/3.3 V LVCMOS clock buffer (Dec 2020, revised Jan 2022): Table 5-1 pins (p.3), 6.1 abs max, 6.3 ROC, 6.4 thermal (p.4), 6.5 EC (p.5-6)
- `examples/imaging-radar/specs/SN74LV1T34.yaml` (SN74LV1T34DBVR): research/sn74lv1t34.pdf (sha256 04b2e1f1ef7a...), TI SCLS743E SN74LV1T34 single buffer with level translation (Dec 2013, revised Feb 2024): Table 5-1 pins (p.4), 6.1 abs max + 6.3 ROC (p.5), thermal + EC (p.6-7)
- `examples/imaging-radar/specs/IWR6843AOP.yaml` (IWR6843ARQGALPR): research/iwr6843aop.pdf (sha256 c83dde22c2e9...), TI SWRS237C IWR6843AOP data sheet (April 2020, revised June 2025)
- `examples/imaging-radar/specs/TPS62810-Q1.yaml` (TPS62810QWRWYRQ1): research/TPS62810-Q1_SLVSDU1.pdf (sha256 329daeb6f833...), TI TPS6281x-Q1 data sheet SLVSDU1K: device table (p.3), Table 5-1 pins (p.4), abs max + ROC + thermal (p.5), EC (p.6-8), SS/TR (p.16), FB (p.17), capacitors (p.18), land RWY0009A (p.49)
- `examples/imaging-radar/specs/TPS628502.yaml` (TPS628502DRLR): research/tps62850x.pdf (sha256 640e5bca2f5a...), TI SLUSEC8C TPS628501/2/3 (March 2021, revised June 2025): Table 5-1 pins (p.3), 6.1 abs max + 6.3 ROC (p.4), 6.4 thermal + 6.5 EC (p.5-6)
- `examples/imaging-radar/specs/MX25R1635F.yaml` (MX25R1635FZUIH0): research/mx25r1635f.pdf (sha256 c460d612ac50...), Macronix MX25R1635F 16 Mbit wide-range serial NOR flash, PM2161 rev. 1.6 (Dec 2018), LCSC C5687033: pins (p.8), abs max (p.64), DC characteristics (p.66-67), ordering (p.77)
- `examples/imaging-radar/specs/XC7A100T-2FGG484I.yaml` (XC7A100T-2FGG484I): research/artix7/ds181_Artix_7_Data_Sheet.pdf (sha256 3f0cb482d645...), AMD DS181 Artix 7 FPGAs Data Sheet: DC and AC Switching Characteristics (v1.27.1, July 2024)
- `examples/imaging-radar/specs/W25Q128JV.yaml` (W25Q128JVSIQ): research/w25q128jv.pdf (sha256 867d8910a15d...), Winbond W25Q128JV 3 V 128 Mbit serial flash, Revision J, LCSC C97521: pins (p.6), QE bit (p.17), abs max and operating range (p.61), ordering (p.76)
- `examples/imaging-radar/specs/MT41K128M16JT-125K.yaml` (MT41K128M16JT-125 IT:K): research/MT41K128M16JT-125_IT_K.pdf (sha256 b64ef4d705c2...), Micron 2Gb x4, x8, x16 DDR3L SDRAM (2Gb_DDR3L.pdf Rev. N 07/16), LCSC C115792
- `examples/imaging-radar/specs/FT601Q.yaml` (FT601Q-B-T): research/ft601.pdf (sha256 9b5b76cc23a6...), FTDI FT600Q-FT601Q IC Datasheet v1.05 (FT_001118), LCSC C1550513: QFN76 pin-out (p.7), pin descriptions (p.8-10), GPIO mode straps (p.12), crystal (p.18), abs max (p.19), DC (p.20-21), self-powered circuit (p.23), package (p.27)
- `examples/imaging-radar/specs/HD3SS3220.yaml` (HD3SS3220IRNHR): research/hd3ss3220.pdf (sha256 44ad645ff24f...), TI HD3SS3220 USB Type-C DRP port controller with SuperSpeed 2:1 mux (SLLSES1E, Jul 2025): pins (p.3-4), abs max and ROC (p.5-6), I/O levels (p.7), power-on timing (p.8), UFP mode (p.15), application (p.26-27)
- `specs/parts/LP5907-3.3.yaml` (LP5907MFX-3.3/NOPB): https://www.ti.com/lit/ds/symlink/lp5907.pdf (sha256 f5deda2f0cd6...), TI SNVS798Q (Apr 2012, rev. Jul 2025): Table 4-2 Pin Functions (SOT-23), 5.1 Abs Max, 5.3 Recommended Operating Conditions, 5.4 Thermal Information (DBV), 5.5 Electrical Characteristics
- `examples/imaging-radar/specs/TPD4E05U06.yaml` (TPD4E05U06DQAR): research/tpd4e05u06.pdf (sha256 798ab5d3cf58...), TI TPDxE05U06 1/4/6-channel ESD protection for SuperSpeed (SLVSBO7O, Aug 2024): DQA pin-out (p.4), recommended operating conditions (p.6), electrical characteristics (p.7)
- `specs/parts/ASM330LHB.yaml` (ASM330LHBTR): https://datasheet.lcsc.com/datasheet/pdf/69dd39ceae5c3949400329323cf8738c.pdf?productCode=C5712251 (sha256 a397954d22cf...), ST DS13773 Rev 7 (Feb 2023): Table 1 Pin description, Table 3 Electrical characteristics, Table 8 Absolute maximum ratings, Table 18 Internal pin status
- `examples/imaging-radar/specs/LP5907-2.8.yaml` (LP5907MFX-2.8/NOPB): research/lp5907.pdf (sha256 f5deda2f0cd6...), TI SNVS798Q LP5907 (Apr 2012, rev. Jul 2025): Table 4-2 pins SOT-23 (p.3), 5.1 abs max + 5.3 ROC (p.4), 5.4 thermal + 5.5 EC (p.5 / 6), orderable table (p.21)
- `examples/imaging-radar/specs/LP5907-1.5.yaml` (LP5907MFX-1.5/NOPB): research/lp5907.pdf (sha256 f5deda2f0cd6...), TI SNVS798Q LP5907 (Apr 2012, rev. Jul 2025): Table 4-2 pins SOT-23 (p.3), 5.1 abs max + 5.3 ROC (p.4), 5.4 thermal + 5.5 EC (p.5 / 6), orderable table (p.21)
- `examples/imaging-radar/specs/DP83TC812R-Q1.yaml` (DP83TC812RRHARQ1): research/dp83tc812.pdf (sha256 5822aa67edd6...), TI SNLS654D DP83TC812S-Q1 / DP83TC812R-Q1 (April 2021, revised July 2026): pins p.6-10, timing p.23-25, straps p.57-59, application p.165-169, RHA0036A p.180-182
- `examples/imaging-radar/specs/TCAN3414DR.yaml` (TCAN3414DR): research/tcan3414.pdf (sha256 554e4c266106...), TI SLLSFS8A TCAN3413 / TCAN3414 (March 2023, rev. November 2023): pins p.3, ratings p.4, supply current p.5, modes p.17, TXD dominant time-out / bias p.20
- `examples/imaging-radar/specs/SN74LVC1G34.yaml` (SN74LVC1G34DCKR): research/sn74lvc1g34.pdf (sha256 a7e247373690...), TI SCES519O SN74LVC1G34 Single Buffer Gate (Dec 2003, revised Oct 2025): Table 4-1 pins (p.3), 5.1 abs max (p.4), 5.3 ROC + 5.4 thermal (p.5), 5.5 EC (p.6), 5.9 Cpd (p.7)
- `examples/imaging-radar/specs/SG-210STF.yaml` (X1G0041710150): research/sg210stf_40m.pdf (sha256 d5d4a301ca2f...), Epson SG-210STF CMOS crystal oscillator data sheet (Chinese, LCSC C256001), one page: specifications, pin map, footprint
- `examples/imaging-radar/specs/SiT8008BI.yaml` (SiT8008BI-21-33E-100.000000): research/sit8008b.pdf (sha256 fcdbddbb6ff5...), SiTime SiT8008B Low Power Programmable Oscillator data sheet, rev 1.08 (18 pages; LCSC C818525)
- `examples/imaging-radar/specs/K3A300001810.yaml` (K3A300001810): research/k3a300001810.pdf (sha256 4bdd41e81919...), Kaiyuexiang (KYX) 3225 30.000 MHz quartz crystal K3A300001810, 18 pF / +-10 ppm (LCSC C19076765): parameters and dimensions (p.2)
- `examples/imaging-radar/specs/K3A250001810.yaml` (K3A250001810): research/k3a250001810.pdf (sha256 04d6259b256d...), Kaiyuexiang (KYX) 3225 25.000 MHz quartz crystal K3A250001810, 18 pF / +-10 ppm (LCSC C18209076): parameters p.2
