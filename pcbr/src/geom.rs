//! Shared 2D geometry and distance-transform helpers.

use crate::model::Pt;

/// Squared Euclidean distance from point `(px, py)` to segment `(ax, ay)-(bx, by)`.
#[inline]
pub fn seg_dist2(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let (dx, dy) = (bx - ax, by - ay);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 { (((px - ax) * dx + (py - ay) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    let (qx, qy) = (ax + t * dx - px, ay + t * dy - py);
    qx * qx + qy * qy
}

/// Euclidean distance from point `(px, py)` to segment `(ax, ay)-(bx, by)`.
#[inline]
pub fn seg_dist(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    seg_dist2(px, py, ax, ay, bx, by).sqrt()
}

/// Signed 2D cross product `(b - a) x (c - a)`.
#[inline]
pub fn orient(a: Pt, b: Pt, c: Pt) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// Distance between segments `a0-a1` and `b0-b1` (either may be degenerate): 0 where they cross or touch.
pub fn seg_seg_dist(a0: Pt, a1: Pt, b0: Pt, b1: Pt) -> f64 {
    let (d1, d2, d3, d4) = (orient(b0, b1, a0), orient(b0, b1, a1), orient(a0, a1, b0), orient(a0, a1, b1));
    if ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0)) && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0)) {
        return 0.0;
    }
    seg_dist(a0[0], a0[1], b0[0], b0[1], b1[0], b1[1])
        .min(seg_dist(a1[0], a1[1], b0[0], b0[1], b1[0], b1[1]))
        .min(seg_dist(b0[0], b0[1], a0[0], a0[1], a1[0], a1[1]))
        .min(seg_dist(b1[0], b1[1], a0[0], a0[1], a1[0], a1[1]))
}

/// Inclusive integer axis-aligned bounding-box overlap test.
#[inline]
pub fn boxes_hit(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
    a.0 <= b.2 && b.0 <= a.2 && a.1 <= b.3 && b.1 <= a.3
}

/// Chamfer 3-4 distance (x3, saturating `u16`) from every cell to the nearest set bit in a 2D bitset.
pub fn chamfer_bits(w: usize, h: usize, bits: &[u64]) -> Vec<u16> {
    let inf = u16::MAX;
    let mut d: Vec<u16> = (0..w * h).map(|c| if (bits[c >> 6] >> (c & 63)) & 1 == 1 { 0 } else { inf }).collect();
    if w == 0 || h == 0 {
        return d;
    }
    for x in 1..w {
        let v = d[x - 1].saturating_add(3);
        if v < d[x] {
            d[x] = v;
        }
    }
    for y in 1..h {
        let row = y * w;
        let prev = row - w;
        {
            let mut v = d[row].min(d[prev].saturating_add(3));
            if w > 1 {
                v = v.min(d[prev + 1].saturating_add(4));
            }
            d[row] = v;
        }
        for x in 1..w.saturating_sub(1) {
            let i = row + x;
            d[i] = d[i]
                .min(d[i - 1].saturating_add(3))
                .min(d[prev + x].saturating_add(3))
                .min(d[prev + x - 1].saturating_add(4))
                .min(d[prev + x + 1].saturating_add(4));
        }
        if w > 1 {
            let x = w - 1;
            let i = row + x;
            d[i] = d[i]
                .min(d[i - 1].saturating_add(3))
                .min(d[prev + x].saturating_add(3))
                .min(d[prev + x - 1].saturating_add(4));
        }
    }
    let last = (h - 1) * w;
    for x in (0..w.saturating_sub(1)).rev() {
        let v = d[last + x + 1].saturating_add(3);
        if v < d[last + x] {
            d[last + x] = v;
        }
    }
    for y in (0..h.saturating_sub(1)).rev() {
        let row = y * w;
        let next = row + w;
        let lx = w - 1;
        {
            let mut v = d[row + lx].min(d[next + lx].saturating_add(3));
            if w > 1 {
                v = v.min(d[next + lx - 1].saturating_add(4));
            }
            d[row + lx] = v;
        }
        for x in (1..lx).rev() {
            let i = row + x;
            d[i] = d[i]
                .min(d[i + 1].saturating_add(3))
                .min(d[next + x].saturating_add(3))
                .min(d[next + x + 1].saturating_add(4))
                .min(d[next + x - 1].saturating_add(4));
        }
        if w > 1 {
            let i = row;
            d[i] = d[i]
                .min(d[i + 1].saturating_add(3))
                .min(d[next].saturating_add(3))
                .min(d[next + 1].saturating_add(4));
        }
    }
    d
}

/// Chamfer 3-4 distance (x3, `u32`) from every cell to the nearest seed cell index.
pub fn chamfer_u32(w: usize, h: usize, seeds: impl IntoIterator<Item = usize>) -> Vec<u32> {
    let inf = u32::MAX / 2;
    let mut dist = vec![inf; w * h];
    for c in seeds {
        dist[c] = 0;
    }
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let mut v = dist[i];
            if x > 0 {
                v = v.min(dist[i - 1] + 3);
            }
            if y > 0 {
                v = v.min(dist[i - w] + 3);
                if x > 0 {
                    v = v.min(dist[i - w - 1] + 4);
                }
                if x + 1 < w {
                    v = v.min(dist[i - w + 1] + 4);
                }
            }
            dist[i] = v;
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let i = y * w + x;
            let mut v = dist[i];
            if x + 1 < w {
                v = v.min(dist[i + 1] + 3);
            }
            if y + 1 < h {
                v = v.min(dist[i + w] + 3);
                if x + 1 < w {
                    v = v.min(dist[i + w + 1] + 4);
                }
                if x > 0 {
                    v = v.min(dist[i + w - 1] + 4);
                }
            }
            dist[i] = v;
        }
    }
    dist
}
