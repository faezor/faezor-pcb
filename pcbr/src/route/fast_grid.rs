//! Precomputed compact spatial lookup tables (`FastGrid`) and local bbox patches.

use super::Grid;
use crate::field::{tile_layer_idx, Fields};
use rayon::prelude::*;

/// Precomputed compact spatial lookup tables over `Fields` (built once per `Ctx` in parallel):
/// - `cell_flags[t]`: single `u32` per tiled cell packing `tr_any_ok` (bits 0..8), `tr_hard_no` (bits 8..16),
///   and `via_flags` (bits 16..24) in one cache line (replaces 3 separate 17.6 MB arrays)
/// - `coarse_min_d1[(cy * cw + cx) * nl + l]`: min(fd.d1, keep_tr) over each 4x4 block for multi-resolution A*
pub const VIA_ANY_OK: u8 = 1;
pub const VIA_HARD_NO: u8 = 2;

#[inline(always)]
pub const fn pack_cell_flags(tr_any_ok: u8, tr_hard_no: u8, via_flags: u8) -> u32 {
    (tr_any_ok as u32) | ((tr_hard_no as u32) << 8) | ((via_flags as u32) << 16)
}

pub struct FastGrid {
    pub cw: usize,
    pub ch: usize,
    pub r_full_std: u16,
    pub r_neck_std: u16,
    pub r_via_std: u16,
    pub r_hole_std: u16,
    pub smd_r_std: f64,
    pub cell_flags: Vec<u32>,
    pub coarse_min_d1: Vec<u16>,
}

impl FastGrid {
    #[inline(always)]
    pub fn via_flag(&self, t: usize) -> u8 {
        (self.cell_flags[t] >> 16) as u8
    }
    #[allow(clippy::too_many_arguments)]
    pub fn build(g: &Grid, f: &Fields, nl: usize, r_full_std: u16, r_neck_std: u16, r_via_std: u16, r_hole_std: u16,
                 smd_r_std: f64) -> FastGrid {
        let tn = g.tn();
        let tw = g.tw();
        let th = g.h.div_ceil(8);
        let cw = g.w >> 2;
        let ch = g.h >> 2;
        let mut cell_flags = vec![0u32; tn];
        let mut coarse_min_d1 = vec![0u16; cw * ch * nl];
        let use_bits = nl <= 8;
        let ng = f.ng;
        let has_pth = !f.pth.is_empty();
        let smd_thr = f.smd_thresh(g, smd_r_std);
        let keep_nonempty: Vec<bool> = (0..nl).map(|l| !f.keep_tr[l].is_empty()).collect();
        let any_keep = keep_nonempty.iter().any(|&b| b);

        // Single-pass fused tile-row build: each 8x8 tile row owns 64*tw fine cells and up to 2 coarse rows
        // (each 8x8 tile holds 2x2 = four 4x4 coarse blocks), eliminating a full second 500+ MB pass over `f.fd`.
        let tile_row_cells = tw * 64;
        let coarse_row_stride = cw * nl;
        let mut coarse_rows_left = ch;
        let mut coarse_slices: Vec<&mut [u16]> = Vec::with_capacity(th);
        let mut rem = coarse_min_d1.as_mut_slice();
        for _ in 0..th {
            let take = coarse_rows_left.min(2);
            coarse_rows_left -= take;
            let (head, tail) = rem.split_at_mut(take * coarse_row_stride);
            coarse_slices.push(head);
            rem = tail;
        }
        cell_flags
            .par_chunks_mut(tile_row_cells)
            .zip(coarse_slices.into_par_iter())
            .enumerate()
            .for_each(|(ty, (fl_row, c_rows))| {
                let row_base_t = ty * tile_row_cells;
                let cy0 = ty * 2;
                let n_cy = if coarse_row_stride == 0 { 0 } else { c_rows.len() / coarse_row_stride };
                for tx in 0..tw {
                    let tile_off = tx * 64;
                    let base_t = row_base_t + tile_off;
                    let fl_c = &mut fl_row[tile_off..tile_off + 64];

                    // Four 4x4 quadrant accumulators (q = (yy >> 2) * 2 + (xx >> 2))
                    let mut q_min = [[u16::MAX; 8]; 4];
                    let mut q_corner_via = [false; 4];
                    let mut q_other_via = [false; 4];
                    let mut q_min_dyn: Vec<u16> = if use_bits { Vec::new() } else { vec![u16::MAX; 4 * nl] };

                    for i in 0..64 {
                        let t = base_t + i;
                        let tile_fd_base = (base_t >> 6) * nl * 64 + i;
                        let mut aok = 0u8;
                        let mut hno = 0u8;
                        let mut v_all_d1 = true;
                        let mut v_any_d2_lt = false;
                        let mut d1_vec = [u16::MAX; 8];
                        let q = ((i >> 5) << 1) | ((i & 7) >> 2);
                        if use_bits {
                            for l in 0..nl {
                                let cell = f.fd[tile_fd_base + (l << 6)];
                                let (d1k, d2k) = if any_keep && keep_nonempty[l] {
                                    let kt = f.keep_tr[l][t];
                                    (cell.d1.min(kt), cell.d2.min(kt))
                                } else {
                                    (cell.d1, cell.d2)
                                };
                                d1_vec[l] = d1k;
                                if d1k >= r_full_std {
                                    aok |= 1u8 << l;
                                }
                                if d2k < r_neck_std {
                                    hno |= 1u8 << l;
                                }
                                if cell.d1 < r_via_std {
                                    v_all_d1 = false;
                                }
                                if cell.d2 < r_via_std {
                                    v_any_d2_lt = true;
                                }
                            }
                            crate::simd::min8_u16(&mut q_min[q], &d1_vec);
                        } else {
                            let qbase = q * nl;
                            for l in 0..nl {
                                let cell = f.fd[tile_fd_base + (l << 6)];
                                let d1k = if any_keep && keep_nonempty[l] {
                                    cell.d1.min(f.keep_tr[l][t])
                                } else {
                                    cell.d1
                                };
                                if d1k < q_min_dyn[qbase + l] {
                                    q_min_dyn[qbase + l] = d1k;
                                }
                                if cell.d1 < r_via_std {
                                    v_all_d1 = false;
                                }
                                if cell.d2 < r_via_std {
                                    v_any_d2_lt = true;
                                }
                            }
                        }
                        let hole_ok = f.hole[t] >= r_hole_std;
                        let smd_ok = smd_thr.is_none_or(|thr| (f.smd[t] as u32) >= thr);
                        let mut vf = 0u8;
                        if hole_ok && smd_ok && v_all_d1 && f.off_pth_any(t, r_hole_std) {
                            let mut kept_ok = true;
                            if ng > 0 {
                                let kb = t * ng;
                                for k in 0..ng {
                                    if f.kept[kb + k].d1 < r_via_std && f.kept_in[kb + k] < r_via_std {
                                        kept_ok = false;
                                        break;
                                    }
                                }
                            }
                            if kept_ok {
                                vf = VIA_ANY_OK;
                            } else if ng > 0 {
                                let kb = t * ng;
                                if (0..ng).any(|k| f.kept[kb + k].d2 < r_via_std && f.kept_in[kb + k] < r_via_std) {
                                    vf = VIA_HARD_NO;
                                }
                            }
                        } else if !hole_ok || !smd_ok || v_any_d2_lt
                            || (ng > 0 && {
                                let kb = t * ng;
                                (0..ng).any(|k| f.kept[kb + k].d2 < r_via_std && f.kept_in[kb + k] < r_via_std)
                            })
                            || (has_pth && f.pth[t].d2 < r_hole_std)
                        {
                            vf = VIA_HARD_NO;
                        }
                        fl_c[i] = pack_cell_flags(aok, hno, vf);
                        if vf == VIA_ANY_OK {
                            if (i & 3) == 0 && ((i >> 3) & 3) == 0 {
                                q_corner_via[q] = true;
                            } else {
                                q_other_via[q] = true;
                            }
                        }
                    }

                    // Flush the 4 quadrants into coarse_min_d1
                    if n_cy > 0 {
                        for qy in 0..n_cy {
                            let _cy = cy0 + qy;
                            let crow = &mut c_rows[qy * coarse_row_stride..(qy + 1) * coarse_row_stride];
                            for qx in 0..2 {
                                let cx = tx * 2 + qx;
                                if cx >= cw {
                                    continue;
                                }
                                let q = qy * 2 + qx;
                                let dst = &mut crow[cx * nl..cx * nl + nl];
                                if use_bits {
                                    if !q_corner_via[q] && q_other_via[q] {
                                        dst.fill(0);
                                    } else {
                                        dst.copy_from_slice(&q_min[q][..nl]);
                                    }
                                } else {
                                    let qbase = q * nl;
                                    dst.copy_from_slice(&q_min_dyn[qbase..qbase + nl]);
                                }
                            }
                        }
                    }
                }
            });
        FastGrid { cw, ch, r_full_std, r_neck_std, r_via_std, r_hole_std, smd_r_std, cell_flags, coarse_min_d1 }
    }
}

/// Owned or borrowed `FastGrid` handle so incremental `pair_length` trial patches reuse `FastGrid` with zero copies.
pub enum FastRef<'a> {
    Owned(FastGrid),
    Borrowed(&'a FastGrid),
}

impl<'a> std::ops::Deref for FastRef<'a> {
    type Target = FastGrid;
    #[inline]
    fn deref(&self) -> &FastGrid {
        match self {
            FastRef::Owned(f) => f,
            FastRef::Borrowed(f) => f,
        }
    }
}

/// Undo log for `FastGrid::patch_bbox`.
pub struct FastGridPatch {
    fl_saved: Vec<(usize, u32)>,
    c_saved: Vec<(usize, u16)>,
}

impl FastGrid {
    /// Incrementally update `cell_flags` and `coarse_min_d1` inside inclusive fine-cell
    /// box `bbox`, returning an undo log that restores every modified entry bit-for-bit.
    pub fn patch_bbox(&mut self, g: &Grid, f: &Fields, nl: usize, bbox: (i32, i32, i32, i32)) -> FastGridPatch {
        let mut fl_saved = Vec::new();
        let mut c_saved = Vec::new();
        if bbox.0 > bbox.2 || bbox.1 > bbox.3 {
            return FastGridPatch { fl_saved, c_saved };
        }
        let x0 = bbox.0.max(0) as usize;
        let y0 = bbox.1.max(0) as usize;
        let x1 = (bbox.2.min(g.w as i32 - 1)).max(0) as usize;
        let y1 = (bbox.3.min(g.h as i32 - 1)).max(0) as usize;
        if x0 > x1 || y0 > y1 {
            return FastGridPatch { fl_saved, c_saved };
        }
        let use_bits = nl <= 8;
        let ng = f.ng;
        let has_pth = !f.pth.is_empty();
        for y in y0..=y1 {
            for x in x0..=x1 {
                let t = g.t(x, y);
                let mut aok = 0u8;
                let mut hno = 0u8;
                let mut v_all_d1 = true;
                let mut v_any_d2_lt = false;
                for l in 0..nl {
                    let cell = f.fd[tile_layer_idx(t, nl, l)];
                    let kt = f.keep(l, t);
                    let d1k = cell.d1.min(kt);
                    let d2k = cell.d2.min(kt);
                    if use_bits {
                        if d1k >= self.r_full_std {
                            aok |= 1u8 << l;
                        }
                        if d2k < self.r_neck_std {
                            hno |= 1u8 << l;
                        }
                    }
                    if cell.d1 < self.r_via_std {
                        v_all_d1 = false;
                    }
                    if cell.d2 < self.r_via_std {
                        v_any_d2_lt = true;
                    }
                }
                let hole_ok = f.hole[t] >= self.r_hole_std;
                let smd_ok = f.off_smd(g, t, self.smd_r_std);
                let mut vf = 0u8;
                if hole_ok && smd_ok && v_all_d1 && f.off_kept_any(t, self.r_via_std) && f.off_pth_any(t, self.r_hole_std) {
                    vf |= VIA_ANY_OK;
                } else if !hole_ok || !smd_ok || v_any_d2_lt
                    || (ng > 0 && (0..ng).any(|k| f.kept[t * ng + k].d2 < self.r_via_std && f.kept_in[t * ng + k] < self.r_via_std))
                    || (has_pth && f.pth[t].d2 < self.r_hole_std)
                {
                    vf |= VIA_HARD_NO;
                }
                let fl = pack_cell_flags(aok, hno, vf);
                if self.cell_flags[t] != fl {
                    fl_saved.push((t, self.cell_flags[t]));
                    self.cell_flags[t] = fl;
                }
            }
        }
        if self.cw > 0 && self.ch > 0 {
            let cx0 = x0 >> 2;
            let cy0 = y0 >> 2;
            let cx1 = (x1 >> 2).min(self.cw - 1);
            let cy1 = (y1 >> 2).min(self.ch - 1);
            if cx0 <= cx1 && cy0 <= cy1 {
                let use_arr = nl <= 8;
                for cy in cy0..=cy1 {
                    let by = cy << 2;
                    for cx in cx0..=cx1 {
                        let bx = cx << 2;
                        let base = (cy * self.cw + cx) * nl;
                        if use_arr {
                            let t00 = g.t(bx, by);
                            let corner_via = (self.via_flag(t00) & VIA_ANY_OK) != 0;
                            let mut any_other_via = false;
                            let mut mn = [u16::MAX; 8];
                            for dy in 0..4 {
                                for dx in 0..4 {
                                    let t = g.t(bx + dx, by + dy);
                                    if !corner_via && (dx != 0 || dy != 0) && (self.via_flag(t) & VIA_ANY_OK) != 0 {
                                        any_other_via = true;
                                    }
                                    for l in 0..nl {
                                        let d = f.fd[tile_layer_idx(t, nl, l)].d1.min(f.keep(l, t));
                                        if d < mn[l] {
                                            mn[l] = d;
                                        }
                                    }
                                }
                            }
                            for l in 0..nl {
                                let nv = if any_other_via { 0 } else { mn[l] };
                                let idx = base + l;
                                if self.coarse_min_d1[idx] != nv {
                                    c_saved.push((idx, self.coarse_min_d1[idx]));
                                    self.coarse_min_d1[idx] = nv;
                                }
                            }
                        } else {
                            for l in 0..nl {
                                let mut m = u16::MAX;
                                for dy in 0..4 {
                                    for dx in 0..4 {
                                        let t = g.t(bx + dx, by + dy);
                                        m = m.min(f.fd[tile_layer_idx(t, nl, l)].d1.min(f.keep(l, t)));
                                    }
                                }
                                let idx = base + l;
                                if self.coarse_min_d1[idx] != m {
                                    c_saved.push((idx, self.coarse_min_d1[idx]));
                                    self.coarse_min_d1[idx] = m;
                                }
                            }
                        }
                    }
                }
            }
        }
        FastGridPatch { fl_saved, c_saved }
    }

    /// Roll back a `FastGridPatch` in exact reverse order.
    pub fn undo_patch(&mut self, patch: FastGridPatch) {
        for (i, v) in patch.c_saved.into_iter().rev() {
            self.coarse_min_d1[i] = v;
        }
        for (i, v) in patch.fl_saved.into_iter().rev() {
            self.cell_flags[i] = v;
        }
    }
}
