//! Predicted zone fills: KiCad's zone filler on the grid, so that pcbr knows after routing which pieces of the pours
//! survive the refill and what they still join (plane stitches, reconnections, dangling copper) without a round trip
//! through KiCad.
//!
//! Per copper layer, zones in priority order (higher first; same-net zones never push each other back): the zone's
//! outline, minus everything within its clearance of other nets' copper (pads, tracks, vias, unplated holes, the fills
//! of higher-priority zones), minus the board's hole clearance round other nets' drilled holes (vias, drilled pads,
//! unplated holes), minus the board-edge clearance and pour keep-outs, minus a thermal gap round its own
//! thermal-relief pads; pieces narrower than its minimum width removed (an opening by half that width); islands that
//! touch none of the net's copper removed (KiCad's "remove islands": always / below an area / never).
//! Accuracy: about half a grid cell (0.0125 mm on 0.025 mm grids). KiCad's own refill and DRC stay the judge.

use crate::field::{poly_cells, shape_cells, stamp, Grid, Items, LayerField, Shape, DQ, HARD, NONET};
use crate::model::{Model, Pad};
use rayon::prelude::*;

/// predicted fills: (zone index, copper layer, sorted grid cells)
pub type Fills = Vec<(usize, usize, Vec<u32>)>;

/// chamfer 3-4 distance (x3) of every window cell to the nearest cell where `set` is false (outside the window: false),
/// using `u16` (capped at `30_000`) + SIMD 8/16-wide vertical/diagonal row relaxation.
fn chamfer_in_u16(ww: usize, wh: usize, set: &[bool]) -> Vec<u16> {
    const INF: u16 = 30_000;
    let mut d: Vec<u16> = set.iter().map(|&b| if b { INF } else { 0 }).collect();
    if ww == 0 || wh == 0 {
        return d;
    }
    // Forward pass (outside the window counts as 0)
    for v in &mut d[..ww] {
        if *v != 0 {
            *v = 3;
        }
    }
    for y in 1..wh {
        let (head, tail) = d.split_at_mut(y * ww);
        let prev = &head[(y - 1) * ww..];
        let cur = &mut tail[..ww];
        if cur[0] != 0 {
            cur[0] = 3;
        }
        crate::simd::chamfer_row_u16(cur, prev);
        for x in 1..ww.saturating_sub(1) {
            let v = cur[x - 1] + 3;
            if v < cur[x] {
                cur[x] = v;
            }
        }
        if ww > 1 {
            let x = ww - 1;
            if cur[x] != 0 {
                cur[x] = cur[x]
                    .min(cur[x - 1] + 3)
                    .min(prev[x] + 3)
                    .min(prev[x - 1] + 4)
                    .min(4);
            }
        }
    }
    // Backward pass
    let last_row = (wh - 1) * ww;
    for v in &mut d[last_row..last_row + ww] {
        if *v != 0 && 3 < *v {
            *v = 3;
        }
    }
    for y in (0..wh.saturating_sub(1)).rev() {
        let (head, tail) = d.split_at_mut((y + 1) * ww);
        let cur = &mut head[y * ww..];
        let next = &tail[..ww];
        let lx = ww - 1;
        if cur[lx] != 0 && 3 < cur[lx] {
            cur[lx] = 3;
        }
        crate::simd::chamfer_row_u16(cur, next);
        for x in (1..lx).rev() {
            let v = cur[x + 1] + 3;
            if v < cur[x] {
                cur[x] = v;
            }
        }
        if ww > 1 && cur[0] != 0 {
            cur[0] = cur[0]
                .min(cur[1] + 3)
                .min(next[0] + 3)
                .min(next[1] + 4)
                .min(4);
        }
    }
    d
}

/// chamfer 3-4 distance (x3) of every window cell to the nearest cell where `din[i] >= r3` (none: 30_000),
/// using `u16` + SIMD 8/16-wide vertical/diagonal row relaxation.
fn chamfer_to_from_in_u16(ww: usize, wh: usize, din: &[u16], r3: u16) -> Vec<u16> {
    const INF: u16 = 30_000;
    let mut d: Vec<u16> = din.iter().map(|&v| if v >= r3 { 0 } else { INF }).collect();
    if ww == 0 || wh == 0 {
        return d;
    }
    for x in 1..ww {
        let v = d[x - 1] + 3;
        if v < d[x] {
            d[x] = v;
        }
    }
    for y in 1..wh {
        let (head, tail) = d.split_at_mut(y * ww);
        let prev = &head[(y - 1) * ww..];
        let cur = &mut tail[..ww];
        let mut v0 = cur[0].min(prev[0] + 3);
        if ww > 1 {
            v0 = v0.min(prev[1] + 4);
        }
        cur[0] = v0;
        crate::simd::chamfer_row_u16(cur, prev);
        for x in 1..ww.saturating_sub(1) {
            let v = cur[x - 1] + 3;
            if v < cur[x] {
                cur[x] = v;
            }
        }
        if ww > 1 {
            let x = ww - 1;
            cur[x] = cur[x]
                .min(cur[x - 1] + 3)
                .min(prev[x] + 3)
                .min(prev[x - 1] + 4);
        }
    }
    let last_row = (wh - 1) * ww;
    for x in (0..ww.saturating_sub(1)).rev() {
        let v = d[last_row + x + 1] + 3;
        if v < d[last_row + x] {
            d[last_row + x] = v;
        }
    }
    for y in (0..wh.saturating_sub(1)).rev() {
        let (head, tail) = d.split_at_mut((y + 1) * ww);
        let cur = &mut head[y * ww..];
        let next = &tail[..ww];
        let lx = ww - 1;
        let mut vl = cur[lx].min(next[lx] + 3);
        if ww > 1 {
            vl = vl.min(next[lx - 1] + 4);
        }
        cur[lx] = vl;
        crate::simd::chamfer_row_u16(cur, next);
        for x in (1..lx).rev() {
            let v = cur[x + 1] + 3;
            if v < cur[x] {
                cur[x] = v;
            }
        }
        if ww > 1 {
            cur[0] = cur[0]
                .min(cur[1] + 3)
                .min(next[0] + 3)
                .min(next[1] + 4);
        }
    }
    d
}

/// Morphological opening of `cand` by chamfer radius `r3`: erodes by `r3` then dilates by `r3`, clipped to `cand`.
fn open_mask(ww: usize, wh: usize, cand: &[bool], r3: u32) -> Vec<bool> {
    let r3_u16 = r3.min(29_999) as u16;
    let din = chamfer_in_u16(ww, wh, cand);
    let dto = chamfer_to_from_in_u16(ww, wh, &din, r3_u16);
    cand.iter().zip(dto.iter()).map(|(&c, &d)| c && d <= r3_u16).collect()
}

/// how a pad meets a zone: "solid", "thermal" or "none"
fn conn_of(p: &Pad, zone_conn: &str) -> &'static str {
    let c = p.zone_conn.as_deref().unwrap_or(zone_conn);
    match c {
        "solid" => "solid",
        "none" => "none",
        "tht_thermal" => if p.drill.is_some() { "thermal" } else { "solid" },
        _ => "thermal",
    }
}

/// the pad's copper bbox on a layer (mm): (x0, y0, x1, y1)
fn pad_bbox(p: &Pad, l: usize) -> Option<(f64, f64, f64, f64)> {
    let mut bb = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (ls, polys) in &p.polys {
        if !ls.contains(&l) {
            continue;
        }
        for poly in polys {
            for q in poly {
                bb = (bb.0.min(q[0]), bb.1.min(q[1]), bb.2.max(q[0]), bb.3.max(q[1]));
            }
        }
    }
    if bb.0.is_finite() { Some(bb) } else { None }
}

/// board edge mask: cells inside the outline and at least `edge_clearance` from it
pub fn edge_ok_mask(g: &Grid, m: &Model) -> Vec<bool> {
    let n = g.n();
    let res = g.res;
    let u = |mm: f64| -> u32 { (mm / res * DQ).ceil().max(0.0) as u32 };
    let edge_dmax = m.rules.edge_clearance + 3.0 * res;
    let edge_dq = ((edge_dmax / res) * DQ).min(65000.0) as u16;
    let mut inside = vec![false; n];
    {
        let mut cells = Vec::new();
        poly_cells(g, &m.outline, 0.0, &mut cells);
        for c in cells {
            inside[c] = true;
        }
    }
    let mut edge = LayerField::new(n, edge_dq);
    for p in &m.outline {
        let k = p.len();
        for i in 0..k {
            stamp(g, &mut edge, &Shape::Seg { a: p[i], b: p[(i + 1) % k], hw: 0.0 }, HARD, edge_dmax, 0.0);
        }
    }
    (0..n).map(|c| inside[c] && edge.d1[c] as u32 >= u(m.rules.edge_clearance)).collect()
}

/// the copper layers a via's land stands on, by its centre (blind/buried vias drill through those only)
pub fn via_land_layers(it: &Items) -> std::collections::HashMap<(u64, u64), u64> {
    let mut land_layers: std::collections::HashMap<(u64, u64), u64> = std::collections::HashMap::new();
    for (l, on) in it.by_layer.iter().enumerate() {
        for (s, _) in on {
            if let Shape::Disk { c, .. } = s {
                *land_layers.entry((c[0].to_bits(), c[1].to_bits())).or_insert(0) |= 1u64 << l.min(63);
            }
        }
    }
    land_layers
}

fn layer_copper_field(g: &Grid, m: &Model, it: &Items, l: usize, label: &(dyn Fn(&str) -> u16 + Sync), dmax: f64, dq: u16) -> LayerField {
    let mut f = LayerField::new(g.n(), dq);
    for (s, net) in &it.by_layer[l] {
        stamp(g, &mut f, s, if net.is_empty() { NONET } else { label(net) }, dmax, 0.0);
    }
    for p in &m.pads {
        // an unplated hole (older exports: a netless drilled pad, as field.rs reads it)
        if let Some(d) = p.drill {
            if !p.plated || p.net.is_empty() {
                stamp(g, &mut f, &Shape::Disk { c: p.pos, r: d[0].max(d[1]) / 2.0 }, NONET, dmax, 0.0);
            }
        }
    }
    for z in &m.zones {
        if let Some(k) = &z.keepout {
            if k.pours && z.layers.contains(&l) {
                stamp(g, &mut f, &Shape::Poly { polys: z.outline.clone() }, HARD, dmax, 0.0);
            }
        }
    }
    f
}

struct ZoneWindow<'a> {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    ww: usize,
    wh: usize,
    cand: Vec<bool>,
    clr: f64,
    outline_len: usize,
    own_pads: Vec<&'a Pad>,
    spokes: Vec<Vec<(f64, f64)>>,
}

#[allow(clippy::too_many_arguments)]
fn zone_cand<'a>(g: &Grid, m: &'a Model, it: &Items, l: usize, zi: usize, me: u16, edge_ok: &[bool],
                 land_layers: &std::collections::HashMap<(u64, u64), u64>, f: &LayerField, taken: &[u16],
                 skip_same_taken: bool, bias: f64) -> Option<ZoneWindow<'a>> {
    let res = g.res;
    let u = |mm: f64| -> u32 { (mm / res * DQ).ceil().max(0.0) as u32 };
    let z = &m.zones[zi];
    let clr = z.clearance.unwrap_or(0.0).max(m.rules.clearance) + bias;
    let mut cells = Vec::new();
    poly_cells(g, &z.outline, 0.0, &mut cells);
    if cells.is_empty() {
        return None;
    }
    let outline_len = cells.len();
    // window: the outline's cells
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for &c in &cells {
        let (x, y) = (c % g.w, c / g.w);
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    let (ww, wh) = (x1 - x0 + 1, y1 - y0 + 1);
    let loc = |c: usize| -> usize { (c / g.w - y0) * ww + (c % g.w - x0) };
    let mut cand = vec![false; ww * wh];
    let cu = u(clr);
    for &c in &cells {
        // a higher-priority zone of the same net keeps what it filled (KiCad: the overlap is the higher one's)
        if edge_ok[c] && f.foreign(c, me) as u32 >= cu && (!skip_same_taken || taken[c] != me) {
            cand[loc(c)] = true;
        }
    }
    // other nets' drilled holes: KiCad's filler keeps the board's hole clearance from the drilled wall as well as
    // the copper clearance from the land. Round a small via the wall's is the larger knock-out (0.3 / 0.15 mm:
    // land 0.15 + 0.09 = 0.24 mm from the centre, wall 0.075 + 0.2 = 0.275), and those 0.035 mm decide whether
    // the strip between such a via and the pour's edge, or the next via, is still as wide as the pour's
    // minimum width (board G rs44i b2: the 1V35 pour on In5 predicted in 5 pieces with a 0.17 mm strip
    // beside FPGA_TDO's via; KiCad's refill cut it there, 6 pieces, and U34.A1 with its piece stayed open)
    let hole_clr = m.rules.hole_clearance;
    if hole_clr > 0.0 {
        let (wx0, wy0, wx1, wy1) = (g.x0 + x0 as f64 * res, g.y0 + y0 as f64 * res, g.x0 + x1 as f64 * res, g.y0 + y1 as f64 * res);
        let mut hc = Vec::new();
        for (c, r, net) in &it.holes {
            if net == &z.net {
                continue;
            }
            if land_layers.get(&(c[0].to_bits(), c[1].to_bits())).is_some_and(|on| on & (1u64 << l.min(63)) == 0) {
                continue;
            }
            let rr = r + hole_clr + bias;
            if c[0] + rr < wx0 || c[0] - rr > wx1 || c[1] + rr < wy0 || c[1] - rr > wy1 {
                continue;
            }
            hc.clear();
            shape_cells(g, &Shape::Disk { c: *c, r: rr }, 0.0, &mut hc);
            for &q in &hc {
                let (x, y) = (q % g.w, q / g.w);
                if x >= x0 && x <= x1 && y >= y0 && y <= y1 {
                    cand[loc(q)] = false;
                }
            }
        }
    }
    // thermal gaps (and the clearance of unconnected pads) round the net's own pads
    let mut spokes: Vec<Vec<(f64, f64)>> = Vec::new(); // per thermal pad: its spoke landing points
    let own_pads: Vec<&Pad> = m.pads.iter().filter(|p| p.net == z.net && p.layers.contains(&l)).collect();
    for p in &own_pads {
        let c = conn_of(p, &z.pad_conn);
        if c == "solid" {
            spokes.push(Vec::new());
            continue;
        }
        let gap = if c == "none" { clr } else { z.thermal_gap };
        for (ls, polys) in &p.polys {
            if ls.contains(&l) {
                let mut pc = Vec::new();
                poly_cells(g, polys, gap, &mut pc);
                for q in pc {
                    let (x, y) = (q % g.w, q / g.w);
                    if x >= x0 && x <= x1 && y >= y0 && y <= y1 {
                        cand[loc(q)] = false;
                    }
                }
            }
        }
        let mut pts = Vec::new();
        if c == "thermal" {
            if let Some(bb) = pad_bbox(p, l) {
                let (cx, cy) = ((bb.0 + bb.2) / 2.0, (bb.1 + bb.3) / 2.0);
                let reach = gap + 1.5 * res;
                pts = vec![(bb.2 + reach, cy), (bb.0 - reach, cy), (cx, bb.3 + reach), (cx, bb.1 - reach)];
            }
        }
        spokes.push(pts);
    }
    Some(ZoneWindow { x0, y0, x1, y1, ww, wh, cand, clr, outline_len, own_pads, spokes })
}

fn open_r3(min_width: f64, res: f64) -> u32 {
    let open_extra: u32 = std::env::var("PCBR_FILL_OPEN").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
    let r3 = (3.0 * min_width / 2.0 / res).floor() as u32;
    if r3 > 0 { r3 + open_extra } else { 0 }
}

/// predict every zone's fill from the copper in `it.by_layer` (its `fills` are ignored); `label` maps nets to labels
pub fn simulate(g: &Grid, m: &Model, it: &Items, label: &(dyn Fn(&str) -> u16 + Sync)) -> Fills {
    let n = g.n();
    let res = g.res;
    // distance fields reach as far as a zone looks: its clearance (a thermal gap only where pads get reliefs); the
    // board edge has its own field
    let thermal = |z: &crate::model::Zone| m.pads.iter().any(|p| p.net == z.net && conn_of(p, &z.pad_conn) != "solid");
    let max_clr = m.zones.iter().filter(|z| z.keepout.is_none())
        .map(|z| z.clearance.unwrap_or(0.0).max(m.rules.clearance) + if thermal(z) { z.thermal_gap.max(0.0) } else { 0.0 })
        .fold(m.rules.clearance, f64::max);
    let dmax = max_clr + 3.0 * res;
    let dq = ((dmax / res) * DQ).min(65000.0) as u16;
    let edge_ok = edge_ok_mask(g, m);
    let nl = m.layers.len();
    let bias: f64 = std::env::var("PCBR_FILL_BIAS").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let land_layers = via_land_layers(it);
    let per_layer: Vec<Fills> = (0..nl).into_par_iter().map(|l| {
        let mut zs: Vec<usize> = (0..m.zones.len()).filter(|&zi| m.zones[zi].keepout.is_none() && m.zones[zi].layers.contains(&l)).collect();
        if zs.is_empty() {
            return Vec::new();
        }
        zs.sort_by_key(|&zi| (std::cmp::Reverse(m.zones[zi].priority), zi));
        let mut f = layer_copper_field(g, m, it, l, label, dmax, dq);
        let mut raw: Vec<(usize, Vec<u32>, Vec<u32>)> = Vec::new(); // (zone, fill cells, cells touched by its net's copper)
        let mut taken = vec![u16::MAX; n]; // the net whose fill holds the cell
        for (zpos, &zi) in zs.iter().enumerate() {
            let z = &m.zones[zi];
            let me = label(&z.net);
            let Some(zw) = zone_cand(g, m, it, l, zi, me, &edge_ok, &land_layers, &f, &taken, true, bias) else {
                continue;
            };
            let (x0, y0, x1, y1, ww, wh) = (zw.x0, zw.y0, zw.x1, zw.y1, zw.ww, zw.wh);
            let loc = |c: usize| -> usize { (c / g.w - y0) * ww + (c % g.w - x0) };
            let dbg = std::env::var("PCBR_FILL_DEBUG").ok().and_then(|v| v.parse::<usize>().ok()) == Some(zi);
            if dbg {
                eprintln!("fill debug zone {zi} {} layer {l} prio {}: outline {} cells, after clearance / edge / gaps {}",
                          z.net, z.priority, zw.outline_len, zw.cand.iter().filter(|&&b| b).count());
            }
            let r3 = open_r3(z.min_width, res);
            let fill: Vec<bool> = if r3 > 0 { open_mask(ww, wh, &zw.cand, r3) } else { zw.cand };
            // the net's copper touching the fill: tracks / vias / solid pads overlapping it, thermal pads by a spoke
            let mut touched: Vec<u32> = Vec::new();
            let mut probe = Vec::new();
            for (s_, net) in &it.by_layer[l] {
                if net != &z.net {
                    continue;
                }
                let (bx0, by0, bx1, by1) = s_.bbox();
                if bx1 < g.x0 + x0 as f64 * res - res || bx0 > g.x0 + x1 as f64 * res + res || by1 < g.y0 + y0 as f64 * res - res
                    || by0 > g.y0 + y1 as f64 * res + res {
                    continue;
                }
                probe.clear();
                shape_cells(g, s_, res, &mut probe);
                for &q in &probe {
                    let (x, y) = (q % g.w, q / g.w);
                    if x >= x0 && x <= x1 && y >= y0 && y <= y1 && fill[loc(q)] {
                        touched.push(q as u32);
                    }
                }
            }
            for (pi, _) in zw.own_pads.iter().enumerate() {
                for &(x, y) in &zw.spokes[pi] {
                    let (ix, iy) = (((x - g.x0) / res).round() as i64, ((y - g.y0) / res).round() as i64);
                    if ix >= x0 as i64 && iy >= y0 as i64 && ix <= x1 as i64 && iy <= y1 as i64 {
                        let q = iy as usize * g.w + ix as usize;
                        if fill[loc(q)] {
                            touched.push(q as u32);
                        }
                    }
                }
            }
            let mut kept: Vec<u32> = Vec::new();
            for y in 0..wh {
                for x in 0..ww {
                    if fill[y * ww + x] {
                        kept.push(((y + y0) * g.w + x + x0) as u32);
                    }
                }
            }
            if dbg {
                eprintln!("fill debug zone {zi}: after the opening {} cells, {} touched by the net's copper", kept.len(), touched.len());
            }
            if kept.is_empty() {
                continue;
            }
            // lower-priority zones of other nets keep their clearance from this fill (skip when none remain)
            if zs[zpos + 1..].iter().any(|&oj| m.zones[oj].net != z.net) {
                stamp(g, &mut f, &Shape::cells(g, kept.clone()), me, dmax, 0.0);
            }
            if zs[zpos + 1..].iter().any(|&oj| m.zones[oj].net == z.net) {
                for &c in &kept {
                    taken[c as usize] = me;
                }
            }
            raw.push((zi, kept, touched));
        }
        // islands: pieces of the layer's fills (touching fills of one net are one piece - KiCad sees them connected)
        // that touch none of the net's copper are removed (per zone: always / below its area / never)
        let mut owner_lab = vec![u16::MAX; n]; // net label of the highest-priority fill holding the cell
        for (zi, cells, _) in &raw {
            let zlab = label(&m.zones[*zi].net);
            for &c in cells {
                if owner_lab[c as usize] == u16::MAX {
                    owner_lab[c as usize] = zlab;
                }
            }
        }
        let mut comp = vec![u32::MAX; n];
        let mut joined: Vec<bool> = Vec::new();
        let mut area: Vec<usize> = Vec::new();
        let mut touched_bits = vec![0u64; n.div_ceil(64)];
        for r in &raw {
            for &c in &r.2 {
                let cu = c as usize;
                touched_bits[cu >> 6] |= 1u64 << (cu & 63);
            }
        }
        for (zi, cells, _) in &raw {
            let zlab = label(&m.zones[*zi].net);
            for &c0 in cells {
                if comp[c0 as usize] != u32::MAX || owner_lab[c0 as usize] != zlab {
                    continue;
                }
                let id = joined.len() as u32;
                let (mut j, mut a) = (false, 0usize);
                let mut stack = vec![c0 as usize];
                comp[c0 as usize] = id;
                while let Some(q) = stack.pop() {
                    a += 1;
                    j = j || ((touched_bits[q >> 6] >> (q & 63)) & 1 != 0);
                    let (x, y) = ((q % g.w) as i64, (q / g.w) as i64);
                    for dy in -1..=1i64 {
                        let yy = y + dy;
                        if yy < 0 || yy >= g.h as i64 {
                            continue;
                        }
                        let row = yy as usize * g.w;
                        for dx in -1..=1i64 {
                            let xx = x + dx;
                            if xx < 0 || xx >= g.w as i64 {
                                continue;
                            }
                            let r = row + xx as usize;
                            if comp[r] == u32::MAX && owner_lab[r] == zlab {
                                comp[r] = id;
                                stack.push(r);
                            }
                        }
                    }
                }
                joined.push(j);
                area.push(a);
            }
        }
        let mut out: Fills = Vec::new();
        for (zi, cells, _) in raw {
            let z = &m.zones[zi];
            let min_cells = (z.min_island_area / (res * res)).ceil() as usize;
            // a zone none of whose pieces joins anything keeps them all (KiCad; its DRC reports isolated copper)
            if !cells.iter().any(|&c| joined[comp[c as usize] as usize]) {
                out.push((zi, l, cells));
                continue;
            }
            let kept: Vec<u32> = cells.into_iter().filter(|&c| {
                let k = comp[c as usize] as usize;
                match z.islands.as_str() {
                    "never" => true,
                    "area" => joined[k] || area[k] >= min_cells,
                    _ => joined[k],
                }
            }).collect();
            if !kept.is_empty() {
                out.push((zi, l, kept));
            }
        }
        out
    }).collect();
    per_layer.into_iter().flatten().collect()
}

/// pieces (8-connected) of a cell set
fn pieces(g: &Grid, cells: &[usize], mark: &mut [u32], gn: u32) -> usize {
    for &c in cells {
        mark[c] = gn; // member, not yet visited
    }
    let mut np = 0;
    for &c in cells {
        if mark[c] != gn {
            continue;
        }
        np += 1;
        let mut st = vec![c];
        mark[c] = gn + 1;
        while let Some(q) = st.pop() {
            let (x, y) = ((q % g.w) as i64, (q / g.w) as i64);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (xx, yy) = (x + dx, y + dy);
                    if xx < 0 || yy < 0 || xx >= g.w as i64 || yy >= g.h as i64 {
                        continue;
                    }
                    let j = yy as usize * g.w + xx as usize;
                    if mark[j] == gn {
                        mark[j] = gn + 1;
                        st.push(j);
                    }
                }
            }
        }
    }
    np
}

/// how well predicted fills match KiCad's (the model's exported fills): per zone and layer (zone, layer, KiCad cells,
/// predicted cells, cells in both, KiCad pieces, predicted pieces)
pub fn compare(g: &Grid, m: &Model, sim: &Fills) -> Vec<(usize, usize, usize, usize, usize, usize, usize)> {
    let mut out = Vec::new();
    let mut mark = vec![0u32; g.n()];
    let mut gn = 1u32;
    let mut inz = vec![0u32; g.n()];
    for (zi, z) in m.zones.iter().enumerate() {
        if z.keepout.is_some() {
            continue;
        }
        for (k, polys) in &z.filled {
            let l: usize = k.parse().unwrap();
            let mut kc = Vec::new();
            poly_cells(g, polys, 0.0, &mut kc);
            gn += 2;
            for &c in &kc {
                inz[c] = gn;
            }
            let sc: Vec<usize> = sim.iter().filter(|s| s.0 == zi && s.1 == l).flat_map(|s| s.2.iter().map(|&c| c as usize)).collect();
            let both = sc.iter().filter(|&&c| inz[c] == gn).count();
            gn += 2;
            let pk = pieces(g, &kc, &mut mark, gn);
            gn += 2;
            let ps = pieces(g, &sc, &mut mark, gn);
            out.push((zi, l, kc.len(), sc.len(), both, pk, ps));
        }
    }
    out
}

/// predicted fill geometry of one plane net on one copper layer without movable routed vias of other nets
pub struct PlaneBase {
    pub x0: usize,
    pub y0: usize,
    pub ww: usize,
    pub wh: usize,
    /// cells that survive the min-width opening in the base fill
    pub fill: Vec<bool>,
    /// chamfer 3-4 depth inside `cand` (a cell is in the eroded core when `din >= r3`, or `fill` when `r3 == 0`)
    pub din: Vec<u32>,
    /// opening chamfer radius (3 units per cell; 0 if min_width == 0)
    pub r3: u32,
    /// effective zone clearance + bias (mm)
    pub clr: f64,
    /// board hole_clearance (mm; 0 if unused)
    pub hole_clr: f64,
    /// PCBR_FILL_BIAS (mm)
    pub bias: f64,
}

/// compute `PlaneBase` for plane net `net` on copper layer `l` using `it` (with movable routed vias omitted)
pub fn plane_base(g: &Grid, m: &Model, it: &Items, l: usize, net: &str, label: &(dyn Fn(&str) -> u16 + Sync)) -> Option<PlaneBase> {
    let edge_ok = edge_ok_mask(g, m);
    let land_layers = via_land_layers(it);
    plane_base_with(g, m, it, l, net, label, &edge_ok, &land_layers)
}

/// like `plane_base`, reusing precomputed `edge_ok` and `land_layers` across parallel plane/layer evaluations
#[allow(clippy::too_many_arguments)]
pub fn plane_base_with(g: &Grid, m: &Model, it: &Items, l: usize, net: &str, label: &(dyn Fn(&str) -> u16 + Sync),
                       edge_ok: &[bool], land_layers: &std::collections::HashMap<(u64, u64), u64>) -> Option<PlaneBase> {
    let n = g.n();
    let res = g.res;
    let mut zs: Vec<usize> = (0..m.zones.len()).filter(|&zi| m.zones[zi].keepout.is_none() && m.zones[zi].layers.contains(&l)).collect();
    zs.sort_by_key(|&zi| (std::cmp::Reverse(m.zones[zi].priority), zi));
    let last_mine = zs.iter().rposition(|&zi| m.zones[zi].net == net)?;
    zs.truncate(last_mine + 1);
    let thermal = |z: &crate::model::Zone| m.pads.iter().any(|p| p.net == z.net && conn_of(p, &z.pad_conn) != "solid");
    let max_clr = zs.iter().map(|&zi| {
        let z = &m.zones[zi];
        z.clearance.unwrap_or(0.0).max(m.rules.clearance) + if thermal(z) { z.thermal_gap.max(0.0) } else { 0.0 }
    }).fold(m.rules.clearance, f64::max);
    let dmax = max_clr + 3.0 * res;
    let dq = ((dmax / res) * DQ).min(65000.0) as u16;
    let bias: f64 = std::env::var("PCBR_FILL_BIAS").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let mut f = layer_copper_field(g, m, it, l, label, dmax, dq);
    let mut taken = vec![u16::MAX; n];
    let mut mine: Vec<(usize, usize, usize, usize, Vec<bool>, u32, f64)> = Vec::new();
    for (idx_z, &zi) in zs.iter().enumerate() {
        let z = &m.zones[zi];
        let me = label(&z.net);
        let is_mine = z.net == net;
        let Some(zw) = zone_cand(g, m, it, l, zi, me, edge_ok, land_layers, &f, &taken, !is_mine, bias) else {
            continue;
        };
        let r3 = open_r3(z.min_width, res);
        if is_mine {
            // if another zone sits after this one before `last_mine`, stamp this zone's fill too
            if idx_z + 1 < zs.len() {
                let fill: Vec<bool> = if r3 > 0 { open_mask(zw.ww, zw.wh, &zw.cand, r3) } else { zw.cand.clone() };
                let mut kept = Vec::new();
                for y in 0..zw.wh {
                    for x in 0..zw.ww {
                        if fill[y * zw.ww + x] {
                            kept.push(((y + zw.y0) * g.w + x + zw.x0) as u32);
                        }
                    }
                }
                if !kept.is_empty() && zs[idx_z + 1..].iter().any(|&oj| m.zones[oj].net != z.net) {
                    stamp(g, &mut f, &Shape::cells(g, kept), me, dmax, 0.0);
                }
            }
            mine.push((zw.x0, zw.y0, zw.ww, zw.wh, zw.cand, r3, zw.clr));
        } else {
            let fill: Vec<bool> = if r3 > 0 { open_mask(zw.ww, zw.wh, &zw.cand, r3) } else { zw.cand };
            let mut kept = Vec::new();
            for y in 0..zw.wh {
                for x in 0..zw.ww {
                    if fill[y * zw.ww + x] {
                        kept.push(((y + zw.y0) * g.w + x + zw.x0) as u32);
                    }
                }
            }
            if !kept.is_empty() {
                stamp(g, &mut f, &Shape::cells(g, kept.clone()), me, dmax, 0.0);
                for &c in &kept {
                    taken[c as usize] = me;
                }
            }
        }
    }
    if mine.is_empty() {
        return None;
    }
    let (x0, y0, ww, wh, cand, r3, clr) = if mine.len() == 1 {
        mine.into_iter().next().unwrap()
    } else {
        let ux0 = mine.iter().map(|m_| m_.0).min().unwrap();
        let uy0 = mine.iter().map(|m_| m_.1).min().unwrap();
        let ux1 = mine.iter().map(|m_| m_.0 + m_.2 - 1).max().unwrap();
        let uy1 = mine.iter().map(|m_| m_.1 + m_.3 - 1).max().unwrap();
        let (uww, uwh) = (ux1 - ux0 + 1, uy1 - uy0 + 1);
        let mut ucand = vec![false; uww * uwh];
        let mut ur3 = 0u32;
        let mut uclr = 0.0f64;
        for (zx0, zy0, zww, zwh, zcand, zr3, zclr) in mine {
            ur3 = ur3.max(zr3);
            uclr = uclr.max(zclr);
            for y in 0..zwh {
                for x in 0..zww {
                    if zcand[y * zww + x] {
                        ucand[(zy0 + y - uy0) * uww + (zx0 + x - ux0)] = true;
                    }
                }
            }
        }
        (ux0, uy0, uww, uwh, ucand, ur3, uclr)
    };
    let din_u16 = chamfer_in_u16(ww, wh, &cand);
    let fill = if r3 > 0 {
        let r3_u16 = r3.min(29_999) as u16;
        let dto = chamfer_to_from_in_u16(ww, wh, &din_u16, r3_u16);
        cand.iter().zip(dto.iter()).map(|(&c, &d)| c && d <= r3_u16).collect()
    } else {
        cand
    };
    let din: Vec<u32> = din_u16.into_iter().map(|v| v as u32).collect();
    Some(PlaneBase { x0, y0, ww, wh, fill, din, r3, clr, hole_clr: m.rules.hole_clearance, bias })
}

/// a routed via of another net that can be moved to un-cut a plane
#[derive(Clone, Debug)]
pub struct MovVia {
    pub id: usize,
    pub x: f64,
    pub y: f64,
    pub r: f64,
    pub drill_r: f64,
    pub weight: u32,
}

/// bridges across cuts in a plane layer and the movable nets whose vias must move off them
#[derive(Clone, Debug)]
pub struct BridgePlan {
    pub core_cells: Vec<u32>,
    pub pinch_cells: Vec<u32>,
    pub culprits: Vec<usize>,
    pub culprit_vias: Vec<(f64, f64)>,
    pub targets_bridged: usize,
    pub cost: u64,
    pub r3: u32,
    pub clr: f64,
    pub bias: f64,
}

/// find the cheapest set of bridges inside `base` reconnecting `unjoined_holes` (and their cut-off fill pieces in
/// `fill_now_cells`) to the largest connected piece of `fill_now_cells`, identifying which `mov_vias` block them
pub fn find_bridges(g: &Grid, base: &PlaneBase, fill_now_cells: &[u32], unjoined_holes: &[([f64; 2], f64)], mov_vias: &[MovVia]) -> Option<BridgePlan> {
    use std::cmp::Reverse;
    use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
    if fill_now_cells.is_empty() || unjoined_holes.is_empty() {
        return None;
    }
    let (x0, y0, ww, wh) = (base.x0, base.y0, base.ww, base.wh);
    let wn = ww * wh;
    let to_loc = |x: f64, y: f64| -> Option<usize> {
        let ix = ((x - g.x0) / g.res).round() as i64;
        let iy = ((y - g.y0) / g.res).round() as i64;
        if ix >= x0 as i64 && iy >= y0 as i64 && (ix as usize) < x0 + ww && (iy as usize) < y0 + wh {
            Some((iy as usize - y0) * ww + (ix as usize - x0))
        } else {
            None
        }
    };
    // 4-connected components of the current predicted fill (matching main.rs plane_mask)
    const EMPTY: u32 = u32::MAX;
    const UNSEEN: u32 = u32::MAX - 1;
    let mut comp = vec![EMPTY; wn];
    for &c in fill_now_cells {
        let (gx, gy) = (c as usize % g.w, c as usize / g.w);
        if gx >= x0 && gx < x0 + ww && gy >= y0 && gy < y0 + wh {
            comp[(gy - y0) * ww + (gx - x0)] = UNSEEN;
        }
    }
    let (mut main_comp, mut main_cnt, mut ncomp) = (EMPTY, 0usize, 0u32);
    let mut stack = Vec::new();
    for i0 in 0..wn {
        if comp[i0] != UNSEEN {
            continue;
        }
        let id = ncomp;
        ncomp += 1;
        comp[i0] = id;
        stack.push(i0);
        let mut cnt = 0usize;
        while let Some(u) = stack.pop() {
            cnt += 1;
            let (lx, ly) = (u % ww, u / ww);
            if lx > 0 && comp[u - 1] == UNSEEN { comp[u - 1] = id; stack.push(u - 1); }
            if lx + 1 < ww && comp[u + 1] == UNSEEN { comp[u + 1] = id; stack.push(u + 1); }
            if ly > 0 && comp[u - ww] == UNSEEN { comp[u - ww] = id; stack.push(u - ww); }
            if ly + 1 < wh && comp[u + ww] == UNSEEN { comp[u + ww] = id; stack.push(u + ww); }
        }
        if cnt > main_cnt {
            main_cnt = cnt;
            main_comp = id;
        }
    }
    if main_comp == EMPTY {
        return None;
    }
    // Map unjoined holes to cut-off fill components or eroded hole seeds inside `base.fill`
    let mut cut_comps: BTreeSet<u32> = BTreeSet::new();
    let mut eroded_targets: Vec<Vec<usize>> = Vec::new();
    let mut seen_eroded: BTreeSet<usize> = BTreeSet::new();
    for &(pos, drill_r) in unjoined_holes {
        let centre = to_loc(pos[0], pos[1]);
        if let Some(ci) = centre {
            if comp[ci] < UNSEEN {
                if comp[ci] != main_comp {
                    cut_comps.insert(comp[ci]);
                }
                continue;
            }
        }
        let r = drill_r + 0.3;
        let mut hit_cut = false;
        let mut ring_base = Vec::new();
        for k in 0..8 {
            let a = k as f64 * std::f64::consts::FRAC_PI_4;
            if let Some(ri) = to_loc(pos[0] + r * a.cos(), pos[1] + r * a.sin()) {
                if comp[ri] < UNSEEN {
                    if comp[ri] != main_comp {
                        cut_comps.insert(comp[ri]);
                        hit_cut = true;
                    }
                } else if base.fill[ri] {
                    ring_base.push(ri);
                }
            }
        }
        if hit_cut {
            continue;
        }
        if let Some(ci) = centre.filter(|&i| base.fill[i]) {
            if seen_eroded.insert(ci) {
                eroded_targets.push(vec![ci]);
            }
        } else if !ring_base.is_empty() {
            ring_base.sort_unstable();
            ring_base.dedup();
            if seen_eroded.insert(ring_base[0]) {
                eroded_targets.push(ring_base);
            }
        }
    }
    if cut_comps.is_empty() && eroded_targets.is_empty() {
        return None;
    }
    // Stamp movable vias' core knockout disks onto the window (counted at most once per net id per cell)
    let r3_mm = (base.r3 as f64 / 3.0) * g.res;
    let ko_of = |mv: &MovVia| -> f64 {
        let land = mv.r + base.clr;
        if base.hole_clr > 0.0 { land.max(mv.drill_r + base.hole_clr + base.bias) } else { land }
    };
    let mut by_net: BTreeMap<usize, Vec<&MovVia>> = BTreeMap::new();
    for mv in mov_vias {
        by_net.entry(mv.id).or_default().push(mv);
    }
    let mut blk_weight = vec![0u32; wn];
    let mut blk_cnt = vec![0u16; wn];
    let mut stamp_id = vec![u32::MAX; wn];
    for (&nid, vs) in &by_net {
        let tag = nid as u32;
        for mv in vs {
            let rr = ko_of(mv) + r3_mm + g.res;
            let (ix0, ix1) = g.span_x(mv.x, mv.x, rr);
            let (iy0, iy1) = g.span_y(mv.y, mv.y, rr);
            let lx0 = ix0.max(x0);
            let lx1 = ix1.min(x0 + ww - 1);
            let ly0 = iy0.max(y0);
            let ly1 = iy1.min(y0 + wh - 1);
            if lx0 > lx1 || ly0 > ly1 {
                continue;
            }
            let rr2 = rr * rr;
            for gy in ly0..=ly1 {
                let y = g.y0 + gy as f64 * g.res;
                let dy2 = (y - mv.y) * (y - mv.y);
                let row = (gy - y0) * ww;
                for gx in lx0..=lx1 {
                    let x = g.x0 + gx as f64 * g.res;
                    if (x - mv.x) * (x - mv.x) + dy2 <= rr2 {
                        let idx = row + (gx - x0);
                        if stamp_id[idx] != tag {
                            stamp_id[idx] = tag;
                            blk_weight[idx] = blk_weight[idx].saturating_add(mv.weight);
                            blk_cnt[idx] = blk_cnt[idx].saturating_add(1);
                        }
                    }
                }
            }
        }
    }
    let core_ok = |i: usize| base.fill[i] && (base.r3 == 0 || base.din[i] >= base.r3);
    let safe_core = |i: usize| core_ok(i) && blk_cnt[i] == 0;
    let comp_seeds = |cid: u32| -> Vec<usize> {
        let s: Vec<usize> = (0..wn).filter(|&i| comp[i] == cid && safe_core(i)).collect();
        if !s.is_empty() { s } else { (0..wn).filter(|&i| comp[i] == cid && base.fill[i]).collect() }
    };
    let main_seeds = comp_seeds(main_comp);
    if main_seeds.is_empty() {
        return None;
    }
    let mut in_s = vec![false; wn];
    for &i in &main_seeds {
        in_s[i] = true;
    }
    let mut targets: Vec<Vec<usize>> = Vec::new();
    for cid in cut_comps {
        let s = comp_seeds(cid);
        if !s.is_empty() {
            targets.push(s);
        }
    }
    targets.extend(eroded_targets);
    let mut tgt_id = vec![-1i32; wn];
    let mut pending = 0usize;
    for (ti, tcells) in targets.iter().enumerate() {
        let mut any = false;
        for &c in tcells {
            if !in_s[c] {
                tgt_id[c] = ti as i32;
                any = true;
            }
        }
        if any {
            pending += 1;
        }
    }
    if pending == 0 {
        return None;
    }
    let dirs: [(i32, i32, u64); 8] = [(1, 0, 10), (-1, 0, 10), (0, 1, 10), (0, -1, 10), (1, 1, 14), (1, -1, 14), (-1, 1, 14), (-1, -1, 14)];
    let has_open_nb = |i: usize, in_s: &[bool]| -> bool {
        let (lx, ly) = ((i % ww) as i32, (i / ww) as i32);
        dirs.iter().any(|&(dx, dy, _)| {
            let (nx, ny) = (lx + dx, ly + dy);
            nx >= 0 && ny >= 0 && (nx as usize) < ww && (ny as usize) < wh && {
                let nb = ny as usize * ww + nx as usize;
                base.fill[nb] && !in_s[nb]
            }
        })
    };
    let mut s_boundary: Vec<usize> = main_seeds.into_iter().filter(|&i| has_open_nb(i, &in_s)).collect();
    let mut dist = vec![u64::MAX; wn];
    let mut prev = vec![u32::MAX; wn];
    let mut touched: Vec<usize> = Vec::new();
    let mut heap: BinaryHeap<(Reverse<u64>, u32)> = BinaryHeap::new();
    let mut core_loc: Vec<usize> = Vec::new();
    let mut pinch_loc: Vec<usize> = Vec::new();
    let mut targets_bridged = 0usize;
    let mut total_cost = 0u64;
    for _ in 0..pending {
        heap.clear();
        s_boundary.retain(|&i| has_open_nb(i, &in_s));
        for &i in &s_boundary {
            dist[i] = 0;
            touched.push(i);
            heap.push((Reverse(0), i as u32));
        }
        let mut hit: Option<(usize, usize, u64)> = None;
        while let Some((Reverse(d), u32_u)) = heap.pop() {
            let u = u32_u as usize;
            if d > dist[u] {
                continue;
            }
            if tgt_id[u] >= 0 {
                hit = Some((u, tgt_id[u] as usize, d));
                break;
            }
            let (lx, ly) = ((u % ww) as i32, (u / ww) as i32);
            for &(dx, dy, slen) in &dirs {
                let (nx, ny) = (lx + dx, ly + dy);
                if nx < 0 || ny < 0 || (nx as usize) >= ww || (ny as usize) >= wh {
                    continue;
                }
                let v = ny as usize * ww + nx as usize;
                if in_s[v] || !base.fill[v] {
                    continue;
                }
                // prevent diagonal squeeze through a checkerboard corner
                if dx != 0 && dy != 0 {
                    let c1 = ly as usize * ww + nx as usize;
                    let c2 = ny as usize * ww + lx as usize;
                    if !base.fill[c1] && !base.fill[c2] {
                        continue;
                    }
                }
                let bc = blk_cnt[v];
                let via_c = if bc == 0 {
                    1u64
                } else {
                    let mult = if bc == 1 { 1 } else { bc as u64 + 2 };
                    blk_weight[v] as u64 * mult
                };
                let geo_c = if core_ok(v) {
                    let margin = base.din[v].saturating_sub(base.r3) / 3;
                    30 / (1 + margin as u64)
                } else {
                    5000
                };
                let nd = d.saturating_add(slen * (via_c + geo_c));
                if nd < dist[v] {
                    if dist[v] == u64::MAX {
                        touched.push(v);
                    }
                    dist[v] = nd;
                    prev[v] = u as u32;
                    heap.push((Reverse(nd), v as u32));
                }
            }
        }
        let Some((hit_u, hit_ti, hit_d)) = hit else {
            for &c in &touched {
                dist[c] = u64::MAX;
                prev[c] = u32::MAX;
            }
            touched.clear();
            break;
        };
        targets_bridged += 1;
        total_cost = total_cost.saturating_add(hit_d);
        let mut path: Vec<usize> = Vec::new();
        let mut cur = hit_u;
        path.push(cur);
        while !in_s[cur] && prev[cur] != u32::MAX {
            let p = prev[cur] as usize;
            let (ax, ay) = (cur % ww, cur / ww);
            let (bx, by) = (p % ww, p / ww);
            if ax != bx && ay != by {
                // insert the better orthogonal corner so the bridge is 4-connected
                let c1 = ay * ww + bx;
                let c2 = by * ww + ax;
                let pick = match (base.fill[c1], base.fill[c2]) {
                    (true, true) => if base.din[c1] >= base.din[c2] { c1 } else { c2 },
                    (true, false) => c1,
                    (false, true) => c2,
                    _ => c1,
                };
                if base.fill[pick] {
                    path.push(pick);
                }
            }
            path.push(p);
            cur = p;
        }
        for &c in &touched {
            dist[c] = u64::MAX;
            prev[c] = u32::MAX;
        }
        touched.clear();
        for &c in &path {
            if core_ok(c) {
                core_loc.push(c);
            } else {
                pinch_loc.push(c);
            }
            if !in_s[c] {
                in_s[c] = true;
                tgt_id[c] = -1;
                s_boundary.push(c);
            }
        }
        for &c in &targets[hit_ti] {
            if !in_s[c] {
                in_s[c] = true;
                s_boundary.push(c);
            }
            tgt_id[c] = -1;
        }
    }
    if targets_bridged == 0 {
        return None;
    }
    let to_global = |v: Vec<usize>| -> Vec<u32> {
        let mut out: Vec<u32> = v.into_iter().map(|i| (((i / ww) + y0) * g.w + (i % ww) + x0) as u32).collect();
        out.sort_unstable();
        out.dedup();
        out
    };
    let core_cells = to_global(core_loc);
    let pinch_cells = to_global(pinch_loc);
    // Identify movable vias interfering with the bridge
    let core_xy: Vec<(f64, f64)> = core_cells.iter().map(|&c| g.xy(c as usize)).collect();
    let pinch_xy: Vec<(f64, f64)> = pinch_cells.iter().map(|&c| g.xy(c as usize)).collect();
    let find_culprits = |extra: f64| -> (Vec<usize>, Vec<(f64, f64)>) {
        let mut ids: Vec<usize> = Vec::new();
        let mut pts: Vec<(f64, f64)> = Vec::new();
        for mv in mov_vias {
            let ko = ko_of(mv);
            let rc = ko + r3_mm + g.res + extra;
            let rp = ko + g.res + extra;
            let rc2 = rc * rc;
            let rp2 = rp * rp;
            let hit = core_xy.iter().any(|&(x, y)| (x - mv.x) * (x - mv.x) + (y - mv.y) * (y - mv.y) <= rc2)
                || pinch_xy.iter().any(|&(x, y)| (x - mv.x) * (x - mv.x) + (y - mv.y) * (y - mv.y) <= rp2);
            if hit {
                ids.push(mv.id);
                pts.push((mv.x, mv.y));
            }
        }
        ids.sort_unstable();
        ids.dedup();
        (ids, pts)
    };
    let (mut culprits, mut culprit_vias) = find_culprits(0.0);
    if culprits.is_empty() {
        (culprits, culprit_vias) = find_culprits(2.0 * g.res);
    }
    if culprits.is_empty() {
        return None;
    }
    Some(BridgePlan { core_cells, pinch_cells, culprits, culprit_vias, targets_bridged, cost: total_cost, r3: base.r3, clr: base.clr, bias: base.bias })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::{items, Grid};
    use crate::model::Model;

    /// a 10 x 10 mm two-layer board: a GND pour on F.Cu over all of it, a GND pad at (2, 5), a track of net S from
    /// (5, 0.5) to (5, 9.5) across the pour (splitting it), and optionally a GND pad at (8, 5)
    fn board(second_pad: bool) -> Model {
        let sq = |x: f64, y: f64, h: f64| serde_json::json!([[x - h, y - h], [x + h, y - h], [x + h, y + h], [x - h, y + h]]);
        let mut pads = vec![serde_json::json!({"ref": "J1", "num": "1", "net": "GND", "pos": [2.0, 5.0], "layers": [0],
                                               "polys": [[[0], [sq(2.0, 5.0, 0.3)]]], "drill": null})];
        if second_pad {
            pads.push(serde_json::json!({"ref": "J2", "num": "1", "net": "GND", "pos": [8.0, 5.0], "layers": [0],
                                         "polys": [[[0], [sq(8.0, 5.0, 0.3)]]], "drill": null}));
        }
        serde_json::from_value(serde_json::json!({
            "layers": ["F.Cu", "B.Cu"],
            "rules": {"clearance": 0.2, "edge_clearance": 0.3, "hole_to_hole": 0.25},
            "outline": [[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]],
            "pads": pads,
            "tracks": [["S", 0, 5.0, 0.5, 5.0, 9.5, 0.2]],
            "vias": [],
            "zones": [{"net": "GND", "layers": [0], "keepout": null, "outline": [[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]],
                       "filled": {}, "priority": 0, "clearance": 0.2, "min_width": 0.2, "islands": "always", "pad_conn": "solid"}],
            "fps": []
        })).unwrap()
    }

    fn grid() -> Grid {
        Grid { w: 410, h: 410, res: 0.025, x0: -0.125, y0: -0.125 }
    }

    fn label(s: &str) -> u16 {
        match s { "GND" => 1, "S" => 2, _ => crate::field::NONET }
    }

    #[test]
    fn a_track_across_a_pour_cuts_off_the_piece_without_a_pad() {
        let m = board(false);
        let g = grid();
        let sim = simulate(&g, &m, &items(&m), &label);
        // only the left piece (with the pad) stays: right of the track nothing of GND is left
        let cells: Vec<u32> = sim.iter().flat_map(|s| s.2.iter().copied()).collect();
        assert!(!cells.is_empty());
        let right = cells.iter().filter(|&&c| g.xy(c as usize).0 > 5.5).count();
        assert_eq!(right, 0, "the piece right of the track joins nothing of GND and is removed");
        // clearance: no fill cell within 0.2 mm of the track's copper (0.1 mm half width)
        let bad: Vec<(f64, f64)> = cells.iter().map(|&c| g.xy(c as usize))
            .filter(|&(x, y)| crate::geom::seg_dist(x, y, 5.0, 0.5, 5.0, 9.5) - 0.1 < 0.2 - 0.0125).take(5).collect();
        assert!(bad.is_empty(), "fill cells within the clearance of the track: {bad:?}");
        // board edge: 0.3 mm kept free
        assert!(cells.iter().all(|&c| { let (x, y) = g.xy(c as usize); x >= 0.3 - 0.0125 && y >= 0.3 - 0.0125 }));
    }

    #[test]
    fn a_second_pad_keeps_its_piece() {
        let m = board(true);
        let g = grid();
        let sim = simulate(&g, &m, &items(&m), &label);
        let cells: Vec<u32> = sim.iter().flat_map(|s| s.2.iter().copied()).collect();
        assert!(cells.iter().any(|&c| g.xy(c as usize).0 > 5.5), "the right piece touches J2's pad");
        let mut mark = vec![0u32; g.n()];
        let all: Vec<usize> = cells.iter().map(|&c| c as usize).collect();
        assert_eq!(pieces(&g, &all, &mut mark, 1), 2, "two pieces, split by the track");
    }

    /// a 10 x 10 mm board: a GND pour over all of F.Cu with a GND pad on either side, cut by a track of net S along
    /// x = 5 that leaves a door `door` mm high at y = 5 (between the two keep-outs of the track's round ends), and
    /// optionally a via of net S (0.3 / 0.15 mm) in the middle of the door, drilled through `via_layers`
    fn door_board(door: f64, hole_clearance: f64, via_layers: Option<(usize, usize)>) -> Model {
        door_board_bars(door, hole_clearance, via_layers, false)
    }

    /// the same with `bars`: a cross bar of net S (1.5 mm) on either track end, so that the door is a corridor 1.5 mm
    /// long and not a pinch between two round ends
    fn door_board_bars(door: f64, hole_clearance: f64, via_layers: Option<(usize, usize)>, bars: bool) -> Model {
        let sq = |x: f64, y: f64, h: f64| serde_json::json!([[x - h, y - h], [x + h, y - h], [x + h, y + h], [x - h, y + h]]);
        // a track end (half width 0.1) keeps the fill 0.1 + 0.09 mm from its end point
        let (ya, yb) = (5.0 - door / 2.0 - 0.19, 5.0 + door / 2.0 + 0.19);
        let vias: Vec<serde_json::Value> = via_layers.iter().map(|&(t, b)| serde_json::json!(["S", 5.0, 5.0, 0.3, 0.15, t, b])).collect();
        let mut tracks = vec![serde_json::json!(["S", 0, 5.0, -0.5, 5.0, ya, 0.2]), serde_json::json!(["S", 0, 5.0, yb, 5.0, 10.5, 0.2])];
        if bars {
            tracks.push(serde_json::json!(["S", 0, 4.25, ya, 5.75, ya, 0.2]));
            tracks.push(serde_json::json!(["S", 0, 4.25, yb, 5.75, yb, 0.2]));
        }
        serde_json::from_value(serde_json::json!({
            "layers": ["F.Cu", "B.Cu"],
            "rules": {"clearance": 0.09, "edge_clearance": 0.3, "hole_to_hole": 0.25, "hole_clearance": hole_clearance},
            "outline": [[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]],
            "pads": [{"ref": "J1", "num": "1", "net": "GND", "pos": [2.0, 5.0], "layers": [0], "polys": [[[0], [sq(2.0, 5.0, 0.3)]]], "drill": null},
                     {"ref": "J2", "num": "1", "net": "GND", "pos": [8.0, 5.0], "layers": [0], "polys": [[[0], [sq(8.0, 5.0, 0.3)]]], "drill": null}],
            "tracks": tracks,
            "vias": vias,
            "zones": [{"net": "GND", "layers": [0], "keepout": null, "outline": [[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]],
                       "filled": {}, "priority": 0, "clearance": 0.09, "min_width": 0.2, "islands": "always", "pad_conn": "solid"}],
            "fps": []
        })).unwrap()
    }

    fn gnd_pieces(m: &Model) -> usize {
        let g = grid();
        let sim = simulate(&g, m, &items(m), &label);
        let all: Vec<usize> = sim.iter().flat_map(|s| s.2.iter().map(|&c| c as usize)).collect();
        let mut mark = vec![0u32; g.n()];
        pieces(&g, &all, &mut mark, 1)
    }

    #[test]
    fn another_nets_via_keeps_the_hole_clearance_from_its_drill() {
        // the door is 1.1 mm high. Round the via's land the copper clearance leaves 0.55 - 0.15 - 0.09 = 0.31 mm of
        // pour on either side: one piece. KiCad's filler also keeps the hole clearance from the drilled wall: with
        // 0.35 mm that is 0.55 - 0.075 - 0.35 = 0.125 mm, under the pour's 0.2 mm minimum width - two pieces
        // (board G rs44i b2: 0.3 / 0.15 mm vias, 0.2 mm hole clearance, the 1V35 pour on In5 predicted in 5
        // pieces where KiCad's refill made 6, and U34.A1 with its piece stayed unconnected)
        assert_eq!(gnd_pieces(&door_board(1.1, 0.0, Some((0, 1)))), 1, "no hole clearance exported: the land's clearance only");
        assert_eq!(gnd_pieces(&door_board(1.1, 0.35, Some((0, 1)))), 2, "the drill's clearance closes the door");
        assert_eq!(gnd_pieces(&door_board(1.1, 0.35, Some((1, 1)))), 1, "a via that is not drilled through this layer takes nothing");
        assert_eq!(gnd_pieces(&door_board(1.1, 0.35, None)), 1, "no via: the door is open");
    }

    #[test]
    fn a_corridor_under_the_minimum_width_is_closed() {
        // a corridor of pour 0.18 mm wide and 1.5 mm long between two keep-outs, minimum width 0.2 mm: no disk of the
        // minimum width fits into it and KiCad drops it. Counted in cells from centre to centre it passed (7 or 8
        // cells, the middle one 4 from the nearest cell outside)
        assert_eq!(gnd_pieces(&door_board_bars(0.18, 0.2, None, true)), 2, "a corridor 0.02 mm under the minimum width");
        assert_eq!(gnd_pieces(&door_board_bars(0.30, 0.2, None, true)), 1, "a corridor well over the minimum width stays");
        // a pinch between two round ends is another matter: the disks that fit on either side of it overlap in it
        // (KiCad: deflate, inflate) and the pour stays one piece with a neck
        assert_eq!(gnd_pieces(&door_board(0.18, 0.2, None)), 1, "a pinch of the same width between two round ends stays");
    }

    #[test]
    fn a_zone_joined_by_nothing_keeps_its_fill() {
        // KiCad: islands are removed from a zone only when some piece of it is joined
        let mut m = board(false);
        m.pads.clear();
        let g = grid();
        let sim = simulate(&g, &m, &items(&m), &label);
        assert!(!sim.is_empty());
    }

    #[test]
    fn find_bridges_finds_the_via_closing_a_plane_door() {
        let g = grid();
        let m_cut = door_board(1.1, 0.35, Some((0, 1)));
        let m_open = door_board(1.1, 0.35, None);
        let sim = simulate(&g, &m_cut, &items(&m_cut), &label);
        let fill_now: Vec<u32> = sim.iter().flat_map(|s| s.2.iter().copied()).collect();
        let base = plane_base(&g, &m_open, &items(&m_open), 0, "GND", &label).expect("base fill");
        let mov = vec![
            MovVia { id: 7, x: 5.0, y: 5.0, r: 0.15, drill_r: 0.075, weight: 100 },
            MovVia { id: 9, x: 2.0, y: 2.0, r: 0.15, drill_r: 0.075, weight: 100 },
        ];
        let plan = find_bridges(&g, &base, &fill_now, &[([2.0, 5.0], 0.075), ([8.0, 5.0], 0.075)], &mov).expect("bridge");
        assert_eq!(plan.targets_bridged, 1);
        assert_eq!(plan.culprits, vec![7], "only the via closing the door, not the distant one");
        assert!(!plan.core_cells.is_empty());
    }
}
