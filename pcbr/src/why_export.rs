//! Structured JSON export of routing bottlenecks, open pockets, conflict clusters,
//! and blocking components/pins (`--why-json <path>` / `PCBR_WHY_JSON=<path>`).

use crate::field::Grid;
use crate::model::{Model, Spec};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Clone, Debug)]
struct BoxRec {
    kind: String,
    bbox: [f64; 4],
    layers: BTreeSet<usize>,
    cells: usize,
    nets: BTreeSet<String>,
    severity: f64,
}

fn seg_intersects_bbox(ax: f64, ay: f64, bx: f64, by: f64, bb: [f64; 4]) -> bool {
    if ax.max(bx) < bb[0] || ax.min(bx) > bb[2] || ay.max(by) < bb[1] || ay.min(by) > bb[3] {
        return false;
    }
    // Check endpoints and midpoint; good fast spatial overlap check
    let in_bb = |x: f64, y: f64| x >= bb[0] && x <= bb[2] && y >= bb[1] && y <= bb[3];
    if in_bb(ax, ay) || in_bb(bx, by) || in_bb(0.5 * (ax + bx), 0.5 * (ay + by)) {
        return true;
    }
    // Liang-Barsky exact segment-AABB clipping
    let (dx, dy) = (bx - ax, by - ay);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for &(p, q) in &[
        (-dx, ax - bb[0]),
        (dx, bb[2] - ax),
        (-dy, ay - bb[1]),
        (dy, bb[3] - ay),
    ] {
        if p.abs() < 1e-12 {
            if q < 0.0 {
                return false;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 { return false; }
                if r > t0 { t0 = r; }
            } else {
                if r < t0 { return false; }
                if r < t1 { t1 = r; }
            }
        }
    }
    t0 <= t1
}

fn boxes_touch(a: [f64; 4], b: [f64; 4], tol: f64) -> bool {
    a[0] - tol <= b[2] && b[0] - tol <= a[2] && a[1] - tol <= b[3] && b[1] - tol <= a[3]
}

fn merge_boxes(mut boxes: Vec<BoxRec>, merge_tol: f64) -> Vec<BoxRec> {
    let mut changed = true;
    while changed {
        changed = false;
        let mut i = 0;
        while i < boxes.len() {
            let mut j = i + 1;
            while j < boxes.len() {
                if boxes[i].kind == boxes[j].kind && boxes_touch(boxes[i].bbox, boxes[j].bbox, merge_tol) {
                    let b = boxes.remove(j);
                    boxes[i].bbox[0] = boxes[i].bbox[0].min(b.bbox[0]);
                    boxes[i].bbox[1] = boxes[i].bbox[1].min(b.bbox[1]);
                    boxes[i].bbox[2] = boxes[i].bbox[2].max(b.bbox[2]);
                    boxes[i].bbox[3] = boxes[i].bbox[3].max(b.bbox[3]);
                    boxes[i].layers.extend(b.layers);
                    boxes[i].cells += b.cells;
                    boxes[i].nets.extend(b.nets);
                    boxes[i].severity += b.severity;
                    changed = true;
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
    }
    boxes.sort_by(|a, b| b.severity.partial_cmp(&a.severity).unwrap_or(std::cmp::Ordering::Equal));
    boxes
}

/// Build structured WHY JSON directly from `pcbr`'s model, spec, grid, and finalized per-net results.
#[allow(clippy::type_complexity)]
pub fn build(
    g: &Grid,
    m: &Model,
    sp: &Spec,
    per_data: &BTreeMap<String, (bool, usize, Vec<(usize, f64, f64, f64, f64, f64)>, Vec<(f64, f64)>, Vec<(u8, i32, i32)>)>,
    tile_mm: f64,
) -> Value {
    let tile = tile_mm.max(0.5);
    let board_x0 = g.x0;
    let board_y0 = g.y0;
    let board_x1 = g.x0 + g.w as f64 * g.res;
    let board_y1 = g.y0 + g.h as f64 * g.res;

    // 1. Cluster conflict cells into spatial hot tiles, then merge touching tiles
    let mut conf_tiles: HashMap<(i32, i32), BoxRec> = HashMap::new();
    for (net_name, (_routed, _isl, _segs, _vias, conf)) in per_data {
        for &(rl, cx, cy) in conf {
            let (x, y) = g.mm(cx, cy);
            let cu_l = sp.route_layers.get(rl as usize).copied().unwrap_or(rl as usize);
            let tx = (x / tile).floor() as i32;
            let ty = (y / tile).floor() as i32;
            let ent = conf_tiles.entry((tx, ty)).or_insert_with(|| BoxRec {
                kind: "conflict_cluster".into(),
                bbox: [tx as f64 * tile, ty as f64 * tile, (tx + 1) as f64 * tile, (ty + 1) as f64 * tile],
                layers: BTreeSet::new(),
                cells: 0,
                nets: BTreeSet::new(),
                severity: 0.0,
            });
            ent.layers.insert(cu_l);
            ent.cells += 1;
            ent.nets.insert(net_name.clone());
            ent.severity += 1.0;
        }
    }
    let mut boxes: Vec<BoxRec> = merge_boxes(conf_tiles.into_values().collect(), 0.25);

    // 2. Unrouted nets: pad bboxes + open pockets + blocking routed nets passing through each pocket
    let mut unrouted_out = Vec::new();
    let mut open_boxes = Vec::new();
    for (net_name, (routed, islands, _segs, _vias, conf)) in per_data {
        if *routed {
            continue;
        }
        let pads: Vec<_> = m.pads.iter().filter(|p| &p.net == net_name).collect();
        let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for p in &pads {
            x0 = x0.min(p.pos[0]);
            y0 = y0.min(p.pos[1]);
            x1 = x1.max(p.pos[0]);
            y1 = y1.max(p.pos[1]);
        }
        let pad_margin = 1.0;
        let bbox = if x0.is_finite() {
            [
                (x0 - pad_margin).max(board_x0),
                (y0 - pad_margin).max(board_y0),
                (x1 + pad_margin).min(board_x1),
                (y1 + pad_margin).min(board_y1),
            ]
        } else {
            [board_x0, board_y0, board_x1, board_y1]
        };

        // Find routed nets whose segments or vias pass through this open net's pocket
        let mut blockers = BTreeSet::new();
        for (other_name, (orouted, _, osegs, ovias, _)) in per_data {
            if other_name == net_name || !orouted {
                continue;
            }
            let hits_seg = osegs.iter().any(|s| seg_intersects_bbox(s.1, s.2, s.3, s.4, bbox));
            let hits_via = ovias.iter().any(|&(vx, vy)| vx >= bbox[0] && vx <= bbox[2] && vy >= bbox[1] && vy <= bbox[3]);
            if hits_seg || hits_via {
                blockers.insert(other_name.clone());
            }
        }
        let mut pocket_nets = blockers.clone();
        pocket_nets.insert(net_name.clone());
        let layers: BTreeSet<usize> = pads.iter().flat_map(|p| p.layers.iter().copied()).collect();
        open_boxes.push(BoxRec {
            kind: "open_pocket".into(),
            bbox,
            layers,
            cells: conf.len(),
            nets: pocket_nets,
            severity: 25.0 + conf.len() as f64 + blockers.len() as f64,
        });

        unrouted_out.push(json!({
            "name": net_name,
            "islands": islands,
            "bbox_mm": bbox.map(|v| (v * 1000.0).round() / 1000.0),
            "conflict_cells": conf.len(),
            "blocking_nets": blockers.into_iter().collect::<Vec<_>>(),
            "pads": pads.iter().map(|p| json!({
                "ref": p.refdes,
                "num": p.num,
                "pos": [((p.pos[0] * 1000.0).round() / 1000.0), ((p.pos[1] * 1000.0).round() / 1000.0)],
            })).collect::<Vec<_>>(),
        }));
    }
    boxes.extend(merge_boxes(open_boxes, 0.5));
    boxes.sort_by(|a, b| b.severity.partial_cmp(&a.severity).unwrap_or(std::cmp::Ordering::Equal));

    // 3. Map hot boxes to blocking components and blocking pins
    let mut pads_by_ref: HashMap<&str, Vec<&crate::model::Pad>> = HashMap::new();
    for p in &m.pads {
        pads_by_ref.entry(p.refdes.as_str()).or_default().push(p);
    }
    let fp_by_ref: HashMap<&str, &crate::model::Fp> = m.fps.iter().map(|f| (f.refdes.as_str(), f)).collect();

    let mut blocking_pins = Vec::new();
    let mut comp_boxes: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    let mut comp_nets: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let tol = 0.5;

    for (bi, hb) in boxes.iter().enumerate() {
        for p in &m.pads {
            let [px, py] = p.pos;
            if px >= hb.bbox[0] - tol && px <= hb.bbox[2] + tol && py >= hb.bbox[1] - tol && py <= hb.bbox[3] + tol {
                comp_boxes.entry(p.refdes.clone()).or_default().insert(bi);
                if !p.net.is_empty() {
                    comp_nets.entry(p.refdes.clone()).or_default().insert(p.net.clone());
                }
                blocking_pins.push(json!({
                    "ref": p.refdes,
                    "num": p.num,
                    "net": p.net,
                    "pos": [((px * 1000.0).round() / 1000.0), ((py * 1000.0).round() / 1000.0)],
                    "hot_box_id": bi,
                }));
            }
        }
        // Also include footprints whose origin sits inside a hot box even if their pads weren't matched
        for fp in &m.fps {
            let [fx, fy] = fp.pos;
            if fx >= hb.bbox[0] - tol && fx <= hb.bbox[2] + tol && fy >= hb.bbox[1] - tol && fy <= hb.bbox[3] + tol {
                comp_boxes.entry(fp.refdes.clone()).or_default().insert(bi);
            }
        }
    }

    let mut blocking_components = Vec::new();
    for (refdes, hids) in &comp_boxes {
        let pads = pads_by_ref.get(refdes.as_str()).map(|v| v.as_slice()).unwrap_or(&[]);
        let (pos, side) = match fp_by_ref.get(refdes.as_str()) {
            Some(fp) => (fp.pos, fp.side.as_str()),
            None => {
                if !pads.is_empty() {
                    let sx: f64 = pads.iter().map(|p| p.pos[0]).sum::<f64>() / pads.len() as f64;
                    let sy: f64 = pads.iter().map(|p| p.pos[1]).sum::<f64>() / pads.len() as f64;
                    ([sx, sy], "F")
                } else {
                    ([0.0, 0.0], "F")
                }
            }
        };
        let unique_pins: HashSet<&str> = pads.iter().map(|p| p.num.as_str()).collect();
        let inv_nets: Vec<String> = comp_nets.get(refdes).map(|s| s.iter().cloned().collect()).unwrap_or_default();
        blocking_components.push(json!({
            "ref": refdes,
            "pos": [((pos[0] * 1000.0).round() / 1000.0), ((pos[1] * 1000.0).round() / 1000.0)],
            "side": side,
            "pad_count": unique_pins.len().max(pads.len()),
            "in_hot_boxes": hids.iter().copied().collect::<Vec<_>>(),
            "involved_nets": inv_nets,
        }));
    }

    let hot_boxes_json: Vec<Value> = boxes
        .iter()
        .enumerate()
        .map(|(bi, hb)| {
            json!({
                "id": bi,
                "kind": hb.kind,
                "bbox_mm": hb.bbox.map(|v| (v * 1000.0).round() / 1000.0),
                "layers": hb.layers.iter().copied().collect::<Vec<_>>(),
                "cells": hb.cells,
                "nets": hb.nets.iter().cloned().collect::<Vec<_>>(),
                "severity": (hb.severity * 100.0).round() / 100.0,
            })
        })
        .collect();

    json!({
        "unrouted_count": unrouted_out.len(),
        "unrouted_nets": unrouted_out,
        "hot_boxes": hot_boxes_json,
        "blocking_components": blocking_components,
        "blocking_pins": blocking_pins,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seg_intersects_bbox_detects_crossing_and_disjoint() {
        let bb = [4.0, 4.0, 8.0, 8.0];
        assert!(seg_intersects_bbox(2.0, 6.0, 10.0, 6.0, bb));
        assert!(seg_intersects_bbox(5.0, 5.0, 6.0, 6.0, bb));
        assert!(!seg_intersects_bbox(0.0, 0.0, 3.0, 3.0, bb));
        assert!(!seg_intersects_bbox(0.0, 9.0, 10.0, 9.0, bb));
    }
}
