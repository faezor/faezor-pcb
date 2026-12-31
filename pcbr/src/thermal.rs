//! thermal-grid: a board's copper on a square grid for the browser's thermal simulation (web/static/js/thermal/,
//! which solves current flow and heat on the GPU and draws it). The same model (tools/board_export.py) and the same
//! rasterisation as the router (field.rs: a cell belongs to the copper that covers its centre).
//!
//!   pcbr thermal-grid <model.json> <out.bin> [cell mm, default 0.25]
//!
//! out.bin, little endian: b"PCBT", u32 version (1), u32 header length, the header (JSON), zero padding to 4 bytes,
//! then u8[n] on-board flags and per copper layer (stack order) u16[n] net (0: none, k: header.nets[k - 1]) and u8[n]
//! copper fill (255: the cell is copper; a track narrower than a cell keeps a chain of cells with fill = its share of
//! a cell's width, so its conductance stays that of the real track). n = nx * ny, row-major, cell (i, j) centred at
//! (x0 + i * res, y0 + j * res) mm.
//! The header: nx, ny, x0, y0, res, layers, thickness (mm), dielectric (mm between neighbouring copper layers, [] if
//! the board has no stackup), nets, pads [{ref, num, net, layer, cells}], barrels [[cell, net, drill, l0, l1]] (vias
//! and plated holes), fps [{ref, side, pos}].

use crate::field::{items, poly_cells, shape_cells, Grid, Shape};
use crate::model::Model;
use serde_json::json;
use std::collections::HashMap;
use std::io::Write;

pub fn main(a: &[String]) {
    if a.len() < 2 {
        eprintln!("usage: pcbr-thermal-grid <model.json> <out.bin> [cell mm]");
        std::process::exit(2);
    }
    let raw: serde_json::Value = crate::model::load(&a[0]);
    let m: Model = serde_json::from_value(raw.clone()).unwrap_or_else(|e| panic!("model: {e}"));
    let res: f64 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(0.25);
    let (bytes, nx, ny) = grid(&m, &raw, res);
    std::fs::File::create(&a[1]).and_then(|mut f| f.write_all(&bytes)).unwrap_or_else(|e| panic!("write {}: {e}", a[1]));
    println!("THERMAL_GRID_OK {nx} x {ny} cells of {res} mm, {} copper layers -> {}", m.layers.len(), a[1]);
}

pub fn grid(m: &Model, raw: &serde_json::Value, res: f64) -> (Vec<u8>, usize, usize) {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in &m.outline {
        for q in p {
            x0 = x0.min(q[0]);
            y0 = y0.min(q[1]);
            x1 = x1.max(q[0]);
            y1 = y1.max(q[1]);
        }
    }
    assert!(x0.is_finite(), "the board has no outline");
    let g = Grid { w: ((x1 - x0) / res).ceil() as usize + 3, h: ((y1 - y0) / res).ceil() as usize + 3, res, x0: x0 - res, y0: y0 - res };
    let (n, nl) = (g.n(), m.layers.len());
    let cell_of = |p: [f64; 2]| -> Option<usize> {
        let (i, j) = (((p[0] - g.x0) / res).round(), ((p[1] - g.y0) / res).round());
        (i >= 0.0 && j >= 0.0 && (i as usize) < g.w && (j as usize) < g.h).then(|| j as usize * g.w + i as usize)
    };
    let mut on = vec![0u8; n];
    let mut cells = Vec::new();
    poly_cells(&g, &m.outline, 0.0, &mut cells);
    for &c in &cells {
        on[c] = 1;
    }
    let mut nets: Vec<String> = Vec::new();
    let mut ids: HashMap<String, u16> = HashMap::new();
    let mut id = |s: &str| -> u16 {
        if s.is_empty() {
            return 0;
        }
        if let Some(&k) = ids.get(s) {
            return k;
        }
        nets.push(s.to_string());
        ids.insert(s.to_string(), nets.len() as u16);
        nets.len() as u16
    };
    let mut lab = vec![vec![0u16; n]; nl];
    let mut fill = vec![vec![0u8; n]; nl];
    let put = |lab: &mut Vec<Vec<u16>>, fill: &mut Vec<Vec<u8>>, on: &[u8], l: usize, c: usize, k: u16, f: u8| {
        if on[c] == 0 {
            return;
        }
        if lab[l][c] == k {
            fill[l][c] = fill[l][c].max(f);
        } else {
            lab[l][c] = k;
            fill[l][c] = f;
        }
    };
    // zone fills, then tracks, via lands and pads on top (what covers a cell centre last wins)
    let it = items(m);
    for l in 0..nl {
        for (s, net, _) in &it.fills[l] {
            let k = id(net);
            cells.clear();
            shape_cells(&g, s, 0.0, &mut cells);
            for &c in &cells {
                put(&mut lab, &mut fill, &on, l, c, k, 255);
            }
        }
    }
    for t in &m.tracks {
        let (k, hw) = (id(&t.0), t.6 / 2.0);
        // at least about one cell wide, so the chain of cells stays joined; the fill keeps the real width
        let grow = (0.75 * res - hw).max(0.0);
        let f = ((t.6 / res).min(1.0) * 255.0).round().max(1.0) as u8;
        cells.clear();
        shape_cells(&g, &Shape::Seg { a: [t.2, t.3], b: [t.4, t.5], hw }, grow, &mut cells);
        for &c in &cells {
            put(&mut lab, &mut fill, &on, t.1, c, k, f);
        }
    }
    let mut barrels: Vec<serde_json::Value> = Vec::new();
    for v in &m.vias {
        let k = id(&v.0);
        let (lt, lb) = (v.5.min(v.6), v.5.max(v.6).min(nl - 1));
        cells.clear();
        shape_cells(&g, &Shape::Disk { c: [v.1, v.2], r: v.3 / 2.0 }, 0.0, &mut cells);
        let centre = cell_of([v.1, v.2]);
        for l in lt..=lb {
            for &c in &cells {
                put(&mut lab, &mut fill, &on, l, c, k, 255);
            }
            // the barrel's own cell is its net's on every layer it passes (the plane round it has an antipad there)
            if let Some(c) = centre {
                put(&mut lab, &mut fill, &on, l, c, k, 255);
            }
        }
        if let Some(c) = centre {
            barrels.push(json!([c, k, v.4, lt, lb]));
        }
    }
    let mut pads: Vec<serde_json::Value> = Vec::new();
    for p in &m.pads {
        let k = id(&p.net);
        for (ls, polys) in &p.polys {
            cells.clear();
            shape_cells(&g, &Shape::Poly { polys: polys.clone() }, 0.0, &mut cells);
            if cells.is_empty() {
                cells.extend(cell_of(p.pos));
            }
            cells.retain(|&c| on[c] != 0);
            for &l in ls {
                for &c in &cells {
                    put(&mut lab, &mut fill, &on, l, c, k, 255);
                }
                if !p.num.is_empty() {
                    pads.push(json!({"ref": p.refdes, "num": p.num, "net": k, "layer": l, "cells": cells}));
                }
            }
        }
        if let (Some(d), true) = (p.drill, p.plated) {
            if let Some(c) = cell_of(p.pos) {
                barrels.push(json!([c, k, d[0].min(d[1]), 0, nl - 1]));
            }
        }
    }
    let stack = raw.get("stackup");
    let header = json!({
        "nx": g.w, "ny": g.h, "x0": g.x0, "y0": g.y0, "res": res, "layers": m.layers,
        "thickness": stack.and_then(|s| s.get("thickness")).cloned().unwrap_or(json!(1.6)),
        "dielectric": stack.and_then(|s| s.get("dielectric")).cloned().unwrap_or(json!([])),
        "nets": nets, "pads": pads, "barrels": barrels,
        "fps": m.fps.iter().map(|f| json!({"ref": f.refdes, "side": f.side, "pos": f.pos})).collect::<Vec<_>>(),
    });
    let hb = serde_json::to_vec(&header).unwrap();
    let mut out = Vec::with_capacity(16 + hb.len() + n * (1 + 3 * nl));
    out.extend_from_slice(b"PCBT");
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(hb.len() as u32).to_le_bytes());
    out.extend_from_slice(&hb);
    while out.len() % 4 != 0 {
        out.push(0);
    }
    out.extend_from_slice(&on);
    for l in 0..nl {
        while out.len() % 2 != 0 {
            out.push(0);
        }
        for &v in &lab[l] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&fill[l]);
    }
    (out, g.w, g.h)
}
