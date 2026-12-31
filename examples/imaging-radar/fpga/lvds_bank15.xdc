# The FPGA pins of the radar data, from fpga_pins.csv
# Bank 15 (VCCO_15 = 2V5): the four radar chips' LVDS outputs into the FPGA, 16 pairs.
# A port is named for the FPGA's side: <pair>_p on the pair's P ball (IBUFDS I), <pair>_n on its N ball
# (IBUFDS IB). On a pair marked INVERTED the board wires the chip's P (net R<k>_LVDS_<x>_P) to the N ball
# (no crossover in the layout): take the IBUFDS output inverted - for a bit clock, the other edge
# (lvds_inverted.csv).
# DIFF_TERM TRUE: the receiver's 100 ohm termination on chip, only with VCCO 2.5 V (UG471 p. 49).

# chip 1 LVDS_CLK: IO_L12_15 - INVERTED: board net R1_LVDS_CLK_P (the chip's P) on the N ball H19
set_property -dict {PACKAGE_PIN J19 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r1_lvds_clk_p]
set_property -dict {PACKAGE_PIN H19 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r1_lvds_clk_n]

# chip 1 LVDS_D0: IO_L9_15 - INVERTED: board net R1_LVDS_D0_P (the chip's P) on the N ball K22
set_property -dict {PACKAGE_PIN K21 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r1_lvds_d0_p]
set_property -dict {PACKAGE_PIN K22 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r1_lvds_d0_n]

# chip 1 LVDS_D1: IO_L21_15
set_property -dict {PACKAGE_PIN K17 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r1_lvds_d1_p]
set_property -dict {PACKAGE_PIN J17 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r1_lvds_d1_n]

# chip 1 LVDS_FRCLK: IO_L7_15 - INVERTED: board net R1_LVDS_FRCLK_P (the chip's P) on the N ball H22
set_property -dict {PACKAGE_PIN J22 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r1_lvds_frclk_p]
set_property -dict {PACKAGE_PIN H22 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r1_lvds_frclk_n]

# chip 2 LVDS_CLK: IO_L13_15 - INVERTED: board net R2_LVDS_CLK_P (the chip's P) on the N ball K19
set_property -dict {PACKAGE_PIN K18 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r2_lvds_clk_p]
set_property -dict {PACKAGE_PIN K19 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r2_lvds_clk_n]

# chip 2 LVDS_D0: IO_L6_15
set_property -dict {PACKAGE_PIN H17 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r2_lvds_d0_p]
set_property -dict {PACKAGE_PIN H18 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r2_lvds_d0_n]

# chip 2 LVDS_D1: IO_L8_15 - INVERTED: board net R2_LVDS_D1_P (the chip's P) on the N ball G20
set_property -dict {PACKAGE_PIN H20 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r2_lvds_d1_p]
set_property -dict {PACKAGE_PIN G20 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r2_lvds_d1_n]

# chip 2 LVDS_FRCLK: IO_L4_15 - INVERTED: board net R2_LVDS_FRCLK_P (the chip's P) on the N ball G18
set_property -dict {PACKAGE_PIN G17 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r2_lvds_frclk_p]
set_property -dict {PACKAGE_PIN G18 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r2_lvds_frclk_n]

# chip 3 LVDS_CLK: IO_L11_15 - INVERTED: board net R3_LVDS_CLK_P (the chip's P) on the N ball J21
set_property -dict {PACKAGE_PIN J20 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r3_lvds_clk_p]
set_property -dict {PACKAGE_PIN J21 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r3_lvds_clk_n]

# chip 3 LVDS_D0: IO_L15_15
set_property -dict {PACKAGE_PIN N22 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r3_lvds_d0_p]
set_property -dict {PACKAGE_PIN M22 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r3_lvds_d0_n]

# chip 3 LVDS_D1: IO_L23_15
set_property -dict {PACKAGE_PIN L16 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r3_lvds_d1_p]
set_property -dict {PACKAGE_PIN K16 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r3_lvds_d1_n]

# chip 3 LVDS_FRCLK: IO_L10_15 - INVERTED: board net R3_LVDS_FRCLK_P (the chip's P) on the N ball L21
set_property -dict {PACKAGE_PIN M21 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r3_lvds_frclk_p]
set_property -dict {PACKAGE_PIN L21 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r3_lvds_frclk_n]

# chip 4 LVDS_CLK: IO_L14_15
set_property -dict {PACKAGE_PIN L19 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r4_lvds_clk_p]
set_property -dict {PACKAGE_PIN L20 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r4_lvds_clk_n]

# chip 4 LVDS_D0: IO_L17_15 - INVERTED: board net R4_LVDS_D0_P (the chip's P) on the N ball N19
set_property -dict {PACKAGE_PIN N18 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r4_lvds_d0_p]
set_property -dict {PACKAGE_PIN N19 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r4_lvds_d0_n]

# chip 4 LVDS_D1: IO_L18_15 - INVERTED: board net R4_LVDS_D1_P (the chip's P) on the N ball M20
set_property -dict {PACKAGE_PIN N20 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r4_lvds_d1_p]
set_property -dict {PACKAGE_PIN M20 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r4_lvds_d1_n]

# chip 4 LVDS_FRCLK: IO_L16_15
set_property -dict {PACKAGE_PIN M18 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r4_lvds_frclk_p]
set_property -dict {PACKAGE_PIN L18 IOSTANDARD LVDS_25 DIFF_TERM TRUE} [get_ports r4_lvds_frclk_n]
