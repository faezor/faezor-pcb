//! `pcbr-thermal-grid`: rasterize a board model (`model.json`) into a binary copper grid (`out.bin`)
//! for the browser thermal simulation.
//!
//! Usage:
//!   pcbr-thermal-grid <model.json> <out.bin> [cell_mm]

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    pcbr::thermal::main(&args);
}
