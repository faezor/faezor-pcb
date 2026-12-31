//! Portable SIMD kernels (`aarch64` NEON, `x86_64` SSE2/AVX2, and scalar fallback)
//! with zero external crate dependencies.

#[inline(always)]
fn update_cell(lab_arr: &mut [u16], d1_arr: &mut [u16], d2_arr: &mut [u16], k: usize, lab: u16, d: u16) {
    let cur = lab_arr[k];
    if cur == lab {
        if d < d1_arr[k] {
            d1_arr[k] = d;
        }
    } else if d < d1_arr[k] {
        d2_arr[k] = d1_arr[k];
        d1_arr[k] = d;
        lab_arr[k] = lab;
    } else if d < d2_arr[k] {
        d2_arr[k] = d;
    }
}

/// Stamp a contiguous horizontal span `lx0..=lx1` of a segment SDF into `lab_arr` / `d1_arr` / `d2_arr`
/// using bit-exact `f64` SIMD (`float64x2_t` NEON, `__m256d` AVX2, `__m128d` SSE2).
#[inline]
#[allow(clippy::too_many_arguments)]
pub fn stamp_seg_row(
    lab_arr: &mut [u16],
    d1_arr: &mut [u16],
    d2_arr: &mut [u16],
    row: usize,
    lx0: usize,
    lx1: usize,
    x0_mm: f64,
    ax: f64,
    pay: f64,
    res: f64,
    abx: f64,
    aby: f64,
    inv_l2: f64,
    hw: f64,
    offset: f64,
    scale: f64,
    rmax2: f64,
    r02: f64,
    lab: u16,
) {
    #[cfg(target_arch = "aarch64")]
    // SAFETY: NEON is baseline on aarch64.
    unsafe {
        stamp_seg_row_neon(
            lab_arr, d1_arr, d2_arr, row, lx0, lx1, x0_mm, ax, pay, res, abx, aby, inv_l2, hw, offset, scale, rmax2, r02, lab,
        );
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 checked at runtime.
            unsafe {
                stamp_seg_row_avx2(
                    lab_arr, d1_arr, d2_arr, row, lx0, lx1, x0_mm, ax, pay, res, abx, aby, inv_l2, hw, offset, scale, rmax2, r02, lab,
                );
            }
            return;
        }
        // SAFETY: SSE2 is baseline on x86_64.
        unsafe {
            stamp_seg_row_sse2(
                lab_arr, d1_arr, d2_arr, row, lx0, lx1, x0_mm, ax, pay, res, abx, aby, inv_l2, hw, offset, scale, rmax2, r02, lab,
            );
        }
        return;
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    stamp_seg_row_scalar(
        lab_arr, d1_arr, d2_arr, row, lx0, lx1, x0_mm, ax, pay, res, abx, aby, inv_l2, hw, offset, scale, rmax2, r02, lab,
    );
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn stamp_seg_row_scalar(
    lab_arr: &mut [u16],
    d1_arr: &mut [u16],
    d2_arr: &mut [u16],
    row: usize,
    lx0: usize,
    lx1: usize,
    x0_mm: f64,
    ax: f64,
    pay: f64,
    res: f64,
    abx: f64,
    aby: f64,
    inv_l2: f64,
    hw: f64,
    offset: f64,
    scale: f64,
    rmax2: f64,
    r02: f64,
    lab: u16,
) {
    for ix in lx0..=lx1 {
        let k = row + ix;
        if lab_arr[k] == lab && d1_arr[k] == 0 {
            continue;
        }
        let pax = (x0_mm + ix as f64 * res) - ax;
        let t = ((pax * abx + pay * aby) * inv_l2).clamp(0.0, 1.0);
        let qx = t * abx - pax;
        let qy = t * aby - pay;
        let d2 = qx * qx + qy * qy;
        if d2 < rmax2 {
            let u = if d2 <= r02 {
                0u16
            } else {
                let d = d2.sqrt() - hw;
                ((d - offset).max(0.0) * scale).min(65000.0) as u16
            };
            update_cell(lab_arr, d1_arr, d2_arr, k, lab, u);
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[allow(clippy::too_many_arguments)]
unsafe fn stamp_seg_row_neon(
    lab_arr: &mut [u16],
    d1_arr: &mut [u16],
    d2_arr: &mut [u16],
    row: usize,
    lx0: usize,
    lx1: usize,
    x0_mm: f64,
    ax: f64,
    pay: f64,
    res: f64,
    abx: f64,
    aby: f64,
    inv_l2: f64,
    hw: f64,
    offset: f64,
    scale: f64,
    rmax2: f64,
    r02: f64,
    lab: u16,
) {
    use std::arch::aarch64::*;
    let len = lx1 - lx0 + 1;
    let chunks = len / 2;
    let mut ix = lx0;
    if chunks > 0 {
        let v_x0 = vdupq_n_f64(x0_mm);
        let v_ax = vdupq_n_f64(ax);
        let v_res = vdupq_n_f64(res);
        let v_two = vdupq_n_f64(2.0);
        let v_abx = vdupq_n_f64(abx);
        let v_aby = vdupq_n_f64(aby);
        let v_pay = vdupq_n_f64(pay);
        let v_pay_aby = vdupq_n_f64(pay * aby);
        let v_inv_l2 = vdupq_n_f64(inv_l2);
        let v_zero = vdupq_n_f64(0.0);
        let v_one = vdupq_n_f64(1.0);
        let v_hw = vdupq_n_f64(hw);
        let v_off = vdupq_n_f64(offset);
        let v_scale = vdupq_n_f64(scale);
        let v_cap = vdupq_n_f64(65000.0);
        let v_rmax2 = vdupq_n_f64(rmax2);
        let v_r02 = vdupq_n_f64(r02);
        let init_ix = [lx0 as f64, (lx0 + 1) as f64];
        let mut v_ix = unsafe { vld1q_f64(init_ix.as_ptr()) };
        for _ in 0..chunks {
            let base = row + ix;
            if !(lab_arr[base] == lab && d1_arr[base] == 0 && lab_arr[base + 1] == lab && d1_arr[base + 1] == 0) {
                let v_pax = vsubq_f64(vaddq_f64(v_x0, vmulq_f64(v_ix, v_res)), v_ax);
                let dot = vaddq_f64(vmulq_f64(v_pax, v_abx), v_pay_aby);
                let t = vminq_f64(vmaxq_f64(vmulq_f64(dot, v_inv_l2), v_zero), v_one);
                let qx = vsubq_f64(vmulq_f64(t, v_abx), v_pax);
                let qy = vsubq_f64(vmulq_f64(t, v_aby), v_pay);
                let d2 = vaddq_f64(vmulq_f64(qx, qx), vmulq_f64(qy, qy));
                let in_m = vcltq_f64(d2, v_rmax2);
                let m0 = vgetq_lane_u64::<0>(in_m);
                let m1 = vgetq_lane_u64::<1>(in_m);
                if (m0 | m1) != 0 {
                    let in_r0 = vcleq_f64(d2, v_r02);
                    let r0_0 = vgetq_lane_u64::<0>(in_r0);
                    let r0_1 = vgetq_lane_u64::<1>(in_r0);
                    if (m0 & !r0_0) == 0 && (m1 & !r0_1) == 0 {
                        if m0 != 0 {
                            update_cell(lab_arr, d1_arr, d2_arr, base, lab, 0);
                        }
                        if m1 != 0 {
                            update_cell(lab_arr, d1_arr, d2_arr, base + 1, lab, 0);
                        }
                    } else {
                        let d = vsubq_f64(vsqrtq_f64(d2), v_hw);
                        let u_f = vminq_f64(vmulq_f64(vmaxq_f64(vsubq_f64(d, v_off), v_zero), v_scale), v_cap);
                        let u_i = vbicq_u64(vcvtq_u64_f64(u_f), in_r0);
                        if m0 != 0 {
                            update_cell(lab_arr, d1_arr, d2_arr, base, lab, vgetq_lane_u64::<0>(u_i) as u16);
                        }
                        if m1 != 0 {
                            update_cell(lab_arr, d1_arr, d2_arr, base + 1, lab, vgetq_lane_u64::<1>(u_i) as u16);
                        }
                    }
                }
            }
            v_ix = vaddq_f64(v_ix, v_two);
            ix += 2;
        }
    }
    if ix <= lx1 {
        stamp_seg_row_scalar(
            lab_arr, d1_arr, d2_arr, row, ix, lx1, x0_mm, ax, pay, res, abx, aby, inv_l2, hw, offset, scale, rmax2, r02, lab,
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
#[allow(clippy::too_many_arguments)]
unsafe fn stamp_seg_row_sse2(
    lab_arr: &mut [u16],
    d1_arr: &mut [u16],
    d2_arr: &mut [u16],
    row: usize,
    lx0: usize,
    lx1: usize,
    x0_mm: f64,
    ax: f64,
    pay: f64,
    res: f64,
    abx: f64,
    aby: f64,
    inv_l2: f64,
    hw: f64,
    offset: f64,
    scale: f64,
    rmax2: f64,
    r02: f64,
    lab: u16,
) {
    use std::arch::x86_64::*;
    let len = lx1 - lx0 + 1;
    let chunks = len / 2;
    let mut ix = lx0;
    if chunks > 0 {
        let v_x0 = _mm_set1_pd(x0_mm);
        let v_ax = _mm_set1_pd(ax);
        let v_res = _mm_set1_pd(res);
        let v_two = _mm_set1_pd(2.0);
        let v_abx = _mm_set1_pd(abx);
        let v_aby = _mm_set1_pd(aby);
        let v_pay = _mm_set1_pd(pay);
        let v_pay_aby = _mm_set1_pd(pay * aby);
        let v_inv_l2 = _mm_set1_pd(inv_l2);
        let v_zero = _mm_setzero_pd();
        let v_one = _mm_set1_pd(1.0);
        let v_hw = _mm_set1_pd(hw);
        let v_off = _mm_set1_pd(offset);
        let v_scale = _mm_set1_pd(scale);
        let v_cap = _mm_set1_pd(65000.0);
        let v_rmax2 = _mm_set1_pd(rmax2);
        let v_r02 = _mm_set1_pd(r02);
        let mut v_ix = _mm_set_pd((lx0 + 1) as f64, lx0 as f64);
        let mut out_u = [0i32; 4];
        for _ in 0..chunks {
            let base = row + ix;
            if !(lab_arr[base] == lab && d1_arr[base] == 0 && lab_arr[base + 1] == lab && d1_arr[base + 1] == 0) {
                let v_pax = _mm_sub_pd(_mm_add_pd(v_x0, _mm_mul_pd(v_ix, v_res)), v_ax);
                let dot = _mm_add_pd(_mm_mul_pd(v_pax, v_abx), v_pay_aby);
                let t = _mm_min_pd(_mm_max_pd(_mm_mul_pd(dot, v_inv_l2), v_zero), v_one);
                let qx = _mm_sub_pd(_mm_mul_pd(t, v_abx), v_pax);
                let qy = _mm_sub_pd(_mm_mul_pd(t, v_aby), v_pay);
                let d2 = _mm_add_pd(_mm_mul_pd(qx, qx), _mm_mul_pd(qy, qy));
                let mask = _mm_movemask_pd(_mm_cmplt_pd(d2, v_rmax2));
                if mask != 0 {
                    let d = _mm_sub_pd(_mm_sqrt_pd(d2), v_hw);
                    let u_f = _mm_min_pd(_mm_mul_pd(_mm_max_pd(_mm_sub_pd(d, v_off), v_zero), v_scale), v_cap);
                    let gt_r0 = _mm_cmpgt_pd(d2, v_r02);
                    let u_i = _mm_cvttpd_epi32(_mm_and_pd(u_f, gt_r0));
                    unsafe { _mm_storeu_si128(out_u.as_mut_ptr() as *mut __m128i, u_i); }
                    if (mask & 1) != 0 {
                        update_cell(lab_arr, d1_arr, d2_arr, base, lab, out_u[0] as u16);
                    }
                    if (mask & 2) != 0 {
                        update_cell(lab_arr, d1_arr, d2_arr, base + 1, lab, out_u[1] as u16);
                    }
                }
            }
            v_ix = _mm_add_pd(v_ix, v_two);
            ix += 2;
        }
    }
    if ix <= lx1 {
        stamp_seg_row_scalar(
            lab_arr, d1_arr, d2_arr, row, ix, lx1, x0_mm, ax, pay, res, abx, aby, inv_l2, hw, offset, scale, rmax2, r02, lab,
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn stamp_seg_row_avx2(
    lab_arr: &mut [u16],
    d1_arr: &mut [u16],
    d2_arr: &mut [u16],
    row: usize,
    lx0: usize,
    lx1: usize,
    x0_mm: f64,
    ax: f64,
    pay: f64,
    res: f64,
    abx: f64,
    aby: f64,
    inv_l2: f64,
    hw: f64,
    offset: f64,
    scale: f64,
    rmax2: f64,
    r02: f64,
    lab: u16,
) {
    use std::arch::x86_64::*;
    let len = lx1 - lx0 + 1;
    let chunks = len / 4;
    let mut ix = lx0;
    if chunks > 0 {
        let v_x0 = _mm256_set1_pd(x0_mm);
        let v_ax = _mm256_set1_pd(ax);
        let v_res = _mm256_set1_pd(res);
        let v_four = _mm256_set1_pd(4.0);
        let v_abx = _mm256_set1_pd(abx);
        let v_aby = _mm256_set1_pd(aby);
        let v_pay = _mm256_set1_pd(pay);
        let v_pay_aby = _mm256_set1_pd(pay * aby);
        let v_inv_l2 = _mm256_set1_pd(inv_l2);
        let v_zero = _mm256_setzero_pd();
        let v_one = _mm256_set1_pd(1.0);
        let v_hw = _mm256_set1_pd(hw);
        let v_off = _mm256_set1_pd(offset);
        let v_scale = _mm256_set1_pd(scale);
        let v_cap = _mm256_set1_pd(65000.0);
        let v_rmax2 = _mm256_set1_pd(rmax2);
        let v_r02 = _mm256_set1_pd(r02);
        let mut v_ix = _mm256_set_pd(
            (lx0 + 3) as f64,
            (lx0 + 2) as f64,
            (lx0 + 1) as f64,
            lx0 as f64,
        );
        let mut out_u = [0i32; 4];
        for _ in 0..chunks {
            let base = row + ix;
            let v_pax = _mm256_sub_pd(_mm256_add_pd(v_x0, _mm256_mul_pd(v_ix, v_res)), v_ax);
            let dot = _mm256_add_pd(_mm256_mul_pd(v_pax, v_abx), v_pay_aby);
            let t = _mm256_min_pd(_mm256_max_pd(_mm256_mul_pd(dot, v_inv_l2), v_zero), v_one);
            let qx = _mm256_sub_pd(_mm256_mul_pd(t, v_abx), v_pax);
            let qy = _mm256_sub_pd(_mm256_mul_pd(t, v_aby), v_pay);
            let d2 = _mm256_add_pd(_mm256_mul_pd(qx, qx), _mm256_mul_pd(qy, qy));
            let mask = _mm256_movemask_pd(_mm256_cmp_pd::<_CMP_LT_OQ>(d2, v_rmax2));
            if mask != 0 {
                let d = _mm256_sub_pd(_mm256_sqrt_pd(d2), v_hw);
                let u_f = _mm256_min_pd(_mm256_mul_pd(_mm256_max_pd(_mm256_sub_pd(d, v_off), v_zero), v_scale), v_cap);
                let gt_r0 = _mm256_cmp_pd::<_CMP_GT_OQ>(d2, v_r02);
                let u_i = _mm256_cvttpd_epi32(_mm256_and_pd(u_f, gt_r0));
                unsafe { _mm_storeu_si128(out_u.as_mut_ptr() as *mut __m128i, u_i); }
                for lane in 0..4 {
                    if (mask >> lane) & 1 != 0 {
                        update_cell(lab_arr, d1_arr, d2_arr, base + lane, lab, out_u[lane] as u16);
                    }
                }
            }
            v_ix = _mm256_add_pd(v_ix, v_four);
            ix += 4;
        }
    }
    if ix <= lx1 {
        stamp_seg_row_scalar(
            lab_arr, d1_arr, d2_arr, row, ix, lx1, x0_mm, ax, pay, res, abx, aby, inv_l2, hw, offset, scale, rmax2, r02, lab,
        );
    }
}

/// Stamp a contiguous horizontal span `lx0..=lx1` of a disk SDF into `lab_arr` / `d1_arr` / `d2_arr`
/// using bit-exact `f64` SIMD.
#[inline]
#[allow(clippy::too_many_arguments)]
pub fn stamp_disk_row(
    lab_arr: &mut [u16],
    d1_arr: &mut [u16],
    d2_arr: &mut [u16],
    row: usize,
    lx0: usize,
    lx1: usize,
    x0_mm: f64,
    cx: f64,
    dy2: f64,
    res: f64,
    r: f64,
    offset: f64,
    scale: f64,
    rmax2: f64,
    r02: f64,
    lab: u16,
) {
    #[cfg(target_arch = "aarch64")]
    unsafe {
        stamp_disk_row_neon(lab_arr, d1_arr, d2_arr, row, lx0, lx1, x0_mm, cx, dy2, res, r, offset, scale, rmax2, r02, lab);
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("avx2") {
            unsafe {
                stamp_disk_row_avx2(lab_arr, d1_arr, d2_arr, row, lx0, lx1, x0_mm, cx, dy2, res, r, offset, scale, rmax2, r02, lab);
            }
            return;
        }
        unsafe {
            stamp_disk_row_sse2(lab_arr, d1_arr, d2_arr, row, lx0, lx1, x0_mm, cx, dy2, res, r, offset, scale, rmax2, r02, lab);
        }
        return;
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    stamp_disk_row_scalar(lab_arr, d1_arr, d2_arr, row, lx0, lx1, x0_mm, cx, dy2, res, r, offset, scale, rmax2, r02, lab);
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn stamp_disk_row_scalar(
    lab_arr: &mut [u16],
    d1_arr: &mut [u16],
    d2_arr: &mut [u16],
    row: usize,
    lx0: usize,
    lx1: usize,
    x0_mm: f64,
    cx: f64,
    dy2: f64,
    res: f64,
    r: f64,
    offset: f64,
    scale: f64,
    rmax2: f64,
    r02: f64,
    lab: u16,
) {
    for ix in lx0..=lx1 {
        let k = row + ix;
        if lab_arr[k] == lab && d1_arr[k] == 0 {
            continue;
        }
        let dx = (x0_mm + ix as f64 * res) - cx;
        let d2 = dx * dx + dy2;
        if d2 < rmax2 {
            let u = if d2 <= r02 {
                0u16
            } else {
                let d = d2.sqrt() - r;
                ((d - offset).max(0.0) * scale).min(65000.0) as u16
            };
            update_cell(lab_arr, d1_arr, d2_arr, k, lab, u);
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[allow(clippy::too_many_arguments)]
unsafe fn stamp_disk_row_neon(
    lab_arr: &mut [u16],
    d1_arr: &mut [u16],
    d2_arr: &mut [u16],
    row: usize,
    lx0: usize,
    lx1: usize,
    x0_mm: f64,
    cx: f64,
    dy2: f64,
    res: f64,
    r: f64,
    offset: f64,
    scale: f64,
    rmax2: f64,
    r02: f64,
    lab: u16,
) {
    use std::arch::aarch64::*;
    let len = lx1 - lx0 + 1;
    let chunks = len / 2;
    let mut ix = lx0;
    if chunks > 0 {
        let v_x0 = vdupq_n_f64(x0_mm);
        let v_cx = vdupq_n_f64(cx);
        let v_res = vdupq_n_f64(res);
        let v_two = vdupq_n_f64(2.0);
        let v_dy2 = vdupq_n_f64(dy2);
        let v_zero = vdupq_n_f64(0.0);
        let v_r = vdupq_n_f64(r);
        let v_off = vdupq_n_f64(offset);
        let v_scale = vdupq_n_f64(scale);
        let v_cap = vdupq_n_f64(65000.0);
        let v_rmax2 = vdupq_n_f64(rmax2);
        let v_r02 = vdupq_n_f64(r02);
        let init_ix = [lx0 as f64, (lx0 + 1) as f64];
        let mut v_ix = unsafe { vld1q_f64(init_ix.as_ptr()) };
        for _ in 0..chunks {
            let base = row + ix;
            if !(lab_arr[base] == lab && d1_arr[base] == 0 && lab_arr[base + 1] == lab && d1_arr[base + 1] == 0) {
                let v_dx = vsubq_f64(vaddq_f64(v_x0, vmulq_f64(v_ix, v_res)), v_cx);
                let d2 = vaddq_f64(vmulq_f64(v_dx, v_dx), v_dy2);
                let in_m = vcltq_f64(d2, v_rmax2);
                let m0 = vgetq_lane_u64::<0>(in_m);
                let m1 = vgetq_lane_u64::<1>(in_m);
                if (m0 | m1) != 0 {
                    let in_r0 = vcleq_f64(d2, v_r02);
                    let r0_0 = vgetq_lane_u64::<0>(in_r0);
                    let r0_1 = vgetq_lane_u64::<1>(in_r0);
                    if (m0 & !r0_0) == 0 && (m1 & !r0_1) == 0 {
                        if m0 != 0 {
                            update_cell(lab_arr, d1_arr, d2_arr, base, lab, 0);
                        }
                        if m1 != 0 {
                            update_cell(lab_arr, d1_arr, d2_arr, base + 1, lab, 0);
                        }
                    } else {
                        let d = vsubq_f64(vsqrtq_f64(d2), v_r);
                        let u_f = vminq_f64(vmulq_f64(vmaxq_f64(vsubq_f64(d, v_off), v_zero), v_scale), v_cap);
                        let u_i = vbicq_u64(vcvtq_u64_f64(u_f), in_r0);
                        if m0 != 0 {
                            update_cell(lab_arr, d1_arr, d2_arr, base, lab, vgetq_lane_u64::<0>(u_i) as u16);
                        }
                        if m1 != 0 {
                            update_cell(lab_arr, d1_arr, d2_arr, base + 1, lab, vgetq_lane_u64::<1>(u_i) as u16);
                        }
                    }
                }
            }
            v_ix = vaddq_f64(v_ix, v_two);
            ix += 2;
        }
    }
    if ix <= lx1 {
        stamp_disk_row_scalar(lab_arr, d1_arr, d2_arr, row, ix, lx1, x0_mm, cx, dy2, res, r, offset, scale, rmax2, r02, lab);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
#[allow(clippy::too_many_arguments)]
unsafe fn stamp_disk_row_sse2(
    lab_arr: &mut [u16],
    d1_arr: &mut [u16],
    d2_arr: &mut [u16],
    row: usize,
    lx0: usize,
    lx1: usize,
    x0_mm: f64,
    cx: f64,
    dy2: f64,
    res: f64,
    r: f64,
    offset: f64,
    scale: f64,
    rmax2: f64,
    r02: f64,
    lab: u16,
) {
    use std::arch::x86_64::*;
    let len = lx1 - lx0 + 1;
    let chunks = len / 2;
    let mut ix = lx0;
    if chunks > 0 {
        let v_x0 = _mm_set1_pd(x0_mm);
        let v_cx = _mm_set1_pd(cx);
        let v_res = _mm_set1_pd(res);
        let v_two = _mm_set1_pd(2.0);
        let v_dy2 = _mm_set1_pd(dy2);
        let v_zero = _mm_setzero_pd();
        let v_r = _mm_set1_pd(r);
        let v_off = _mm_set1_pd(offset);
        let v_scale = _mm_set1_pd(scale);
        let v_cap = _mm_set1_pd(65000.0);
        let v_rmax2 = _mm_set1_pd(rmax2);
        let v_r02 = _mm_set1_pd(r02);
        let mut v_ix = _mm_set_pd((lx0 + 1) as f64, lx0 as f64);
        let mut out_u = [0i32; 4];
        for _ in 0..chunks {
            let base = row + ix;
            let v_dx = _mm_sub_pd(_mm_add_pd(v_x0, _mm_mul_pd(v_ix, v_res)), v_cx);
            let d2 = _mm_add_pd(_mm_mul_pd(v_dx, v_dx), v_dy2);
            let mask = _mm_movemask_pd(_mm_cmplt_pd(d2, v_rmax2));
            if mask != 0 {
                let d = _mm_sub_pd(_mm_sqrt_pd(d2), v_r);
                let u_f = _mm_min_pd(_mm_mul_pd(_mm_max_pd(_mm_sub_pd(d, v_off), v_zero), v_scale), v_cap);
                let gt_r0 = _mm_cmpgt_pd(d2, v_r02);
                let u_i = _mm_cvttpd_epi32(_mm_and_pd(u_f, gt_r0));
                unsafe { _mm_storeu_si128(out_u.as_mut_ptr() as *mut __m128i, u_i); }
                if (mask & 1) != 0 {
                    update_cell(lab_arr, d1_arr, d2_arr, base, lab, out_u[0] as u16);
                }
                if (mask & 2) != 0 {
                    update_cell(lab_arr, d1_arr, d2_arr, base + 1, lab, out_u[1] as u16);
                }
            }
            v_ix = _mm_add_pd(v_ix, v_two);
            ix += 2;
        }
    }
    if ix <= lx1 {
        stamp_disk_row_scalar(lab_arr, d1_arr, d2_arr, row, ix, lx1, x0_mm, cx, dy2, res, r, offset, scale, rmax2, r02, lab);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn stamp_disk_row_avx2(
    lab_arr: &mut [u16],
    d1_arr: &mut [u16],
    d2_arr: &mut [u16],
    row: usize,
    lx0: usize,
    lx1: usize,
    x0_mm: f64,
    cx: f64,
    dy2: f64,
    res: f64,
    r: f64,
    offset: f64,
    scale: f64,
    rmax2: f64,
    r02: f64,
    lab: u16,
) {
    use std::arch::x86_64::*;
    let len = lx1 - lx0 + 1;
    let chunks = len / 4;
    let mut ix = lx0;
    if chunks > 0 {
        let v_x0 = _mm256_set1_pd(x0_mm);
        let v_cx = _mm256_set1_pd(cx);
        let v_res = _mm256_set1_pd(res);
        let v_four = _mm256_set1_pd(4.0);
        let v_dy2 = _mm256_set1_pd(dy2);
        let v_zero = _mm256_setzero_pd();
        let v_r = _mm256_set1_pd(r);
        let v_off = _mm256_set1_pd(offset);
        let v_scale = _mm256_set1_pd(scale);
        let v_cap = _mm256_set1_pd(65000.0);
        let v_rmax2 = _mm256_set1_pd(rmax2);
        let v_r02 = _mm256_set1_pd(r02);
        let mut v_ix = _mm256_set_pd(
            (lx0 + 3) as f64,
            (lx0 + 2) as f64,
            (lx0 + 1) as f64,
            lx0 as f64,
        );
        let mut out_u = [0i32; 4];
        for _ in 0..chunks {
            let base = row + ix;
            let v_dx = _mm256_sub_pd(_mm256_add_pd(v_x0, _mm256_mul_pd(v_ix, v_res)), v_cx);
            let d2 = _mm256_add_pd(_mm256_mul_pd(v_dx, v_dx), v_dy2);
            let mask = _mm256_movemask_pd(_mm256_cmp_pd::<_CMP_LT_OQ>(d2, v_rmax2));
            if mask != 0 {
                let d = _mm256_sub_pd(_mm256_sqrt_pd(d2), v_r);
                let u_f = _mm256_min_pd(_mm256_mul_pd(_mm256_max_pd(_mm256_sub_pd(d, v_off), v_zero), v_scale), v_cap);
                let gt_r0 = _mm256_cmp_pd::<_CMP_GT_OQ>(d2, v_r02);
                let u_i = _mm256_cvttpd_epi32(_mm256_and_pd(u_f, gt_r0));
                unsafe { _mm_storeu_si128(out_u.as_mut_ptr() as *mut __m128i, u_i); }
                for lane in 0..4 {
                    if (mask >> lane) & 1 != 0 {
                        update_cell(lab_arr, d1_arr, d2_arr, base + lane, lab, out_u[lane] as u16);
                    }
                }
            }
            v_ix = _mm256_add_pd(v_ix, v_four);
            ix += 4;
        }
    }
    if ix <= lx1 {
        stamp_disk_row_scalar(lab_arr, d1_arr, d2_arr, row, ix, lx1, x0_mm, cx, dy2, res, r, offset, scale, rmax2, r02, lab);
    }
}

/// Stamp a contiguous horizontal span `lx0..=lx1` of a single-channel min-distance disk into `dst` (e.g. `hole`)
/// using bit-exact `f64` SIMD.
#[inline]
#[allow(clippy::too_many_arguments)]
pub fn stamp_min_disk_row(
    dst: &mut [u16],
    row: usize,
    lx0: usize,
    lx1: usize,
    x0_mm: f64,
    cx: f64,
    dy2: f64,
    res: f64,
    r: f64,
    scale: f64,
    rmax2: f64,
    r2: f64,
) {
    #[cfg(target_arch = "aarch64")]
    unsafe {
        stamp_min_disk_row_neon(dst, row, lx0, lx1, x0_mm, cx, dy2, res, r, scale, rmax2, r2);
        return;
    }
    #[cfg(target_arch = "x86_64")]
    unsafe {
        stamp_min_disk_row_sse2(dst, row, lx0, lx1, x0_mm, cx, dy2, res, r, scale, rmax2, r2);
        return;
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    stamp_min_disk_row_scalar(dst, row, lx0, lx1, x0_mm, cx, dy2, res, r, scale, rmax2, r2);
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn stamp_min_disk_row_scalar(
    dst: &mut [u16],
    row: usize,
    lx0: usize,
    lx1: usize,
    x0_mm: f64,
    cx: f64,
    dy2: f64,
    res: f64,
    r: f64,
    scale: f64,
    rmax2: f64,
    r2: f64,
) {
    for ix in lx0..=lx1 {
        let dx = (x0_mm + ix as f64 * res) - cx;
        let d2 = dx * dx + dy2;
        if d2 < rmax2 {
            let u = if d2 <= r2 { 0 } else { ((d2.sqrt() - r) * scale).min(65000.0) as u16 };
            let k = row + ix;
            if u < dst[k] {
                dst[k] = u;
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[allow(clippy::too_many_arguments)]
unsafe fn stamp_min_disk_row_neon(
    dst: &mut [u16],
    row: usize,
    lx0: usize,
    lx1: usize,
    x0_mm: f64,
    cx: f64,
    dy2: f64,
    res: f64,
    r: f64,
    scale: f64,
    rmax2: f64,
    r2: f64,
) {
    use std::arch::aarch64::*;
    let len = lx1 - lx0 + 1;
    let chunks = len / 2;
    let mut ix = lx0;
    if chunks > 0 {
        let v_x0 = vdupq_n_f64(x0_mm);
        let v_cx = vdupq_n_f64(cx);
        let v_res = vdupq_n_f64(res);
        let v_two = vdupq_n_f64(2.0);
        let v_dy2 = vdupq_n_f64(dy2);
        let v_zero = vdupq_n_f64(0.0);
        let v_r = vdupq_n_f64(r);
        let v_scale = vdupq_n_f64(scale);
        let v_cap = vdupq_n_f64(65000.0);
        let v_rmax2 = vdupq_n_f64(rmax2);
        let v_r2 = vdupq_n_f64(r2);
        let init_ix = [lx0 as f64, (lx0 + 1) as f64];
        let mut v_ix = unsafe { vld1q_f64(init_ix.as_ptr()) };
        for _ in 0..chunks {
            let v_dx = vsubq_f64(vaddq_f64(v_x0, vmulq_f64(v_ix, v_res)), v_cx);
            let d2 = vaddq_f64(vmulq_f64(v_dx, v_dx), v_dy2);
            let in_m = vcltq_f64(d2, v_rmax2);
            let m0 = vgetq_lane_u64::<0>(in_m);
            let m1 = vgetq_lane_u64::<1>(in_m);
            if (m0 | m1) != 0 {
                let in_r = vcleq_f64(d2, v_r2);
                let r0 = vgetq_lane_u64::<0>(in_r);
                let r1 = vgetq_lane_u64::<1>(in_r);
                let base = row + ix;
                if (m0 & !r0) == 0 && (m1 & !r1) == 0 {
                    if m0 != 0 { dst[base] = 0; }
                    if m1 != 0 { dst[base + 1] = 0; }
                } else {
                    let u_f = vminq_f64(vmulq_f64(vmaxq_f64(vsubq_f64(vsqrtq_f64(d2), v_r), v_zero), v_scale), v_cap);
                    let u_i = vbicq_u64(vcvtq_u64_f64(u_f), in_r);
                    if m0 != 0 {
                        let u = vgetq_lane_u64::<0>(u_i) as u16;
                        if u < dst[base] { dst[base] = u; }
                    }
                    if m1 != 0 {
                        let u = vgetq_lane_u64::<1>(u_i) as u16;
                        if u < dst[base + 1] { dst[base + 1] = u; }
                    }
                }
            }
            v_ix = vaddq_f64(v_ix, v_two);
            ix += 2;
        }
    }
    if ix <= lx1 {
        stamp_min_disk_row_scalar(dst, row, ix, lx1, x0_mm, cx, dy2, res, r, scale, rmax2, r2);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
#[allow(clippy::too_many_arguments)]
unsafe fn stamp_min_disk_row_sse2(
    dst: &mut [u16],
    row: usize,
    lx0: usize,
    lx1: usize,
    x0_mm: f64,
    cx: f64,
    dy2: f64,
    res: f64,
    r: f64,
    scale: f64,
    rmax2: f64,
    r2: f64,
) {
    use std::arch::x86_64::*;
    let len = lx1 - lx0 + 1;
    let chunks = len / 2;
    let mut ix = lx0;
    if chunks > 0 {
        let v_x0 = _mm_set1_pd(x0_mm);
        let v_cx = _mm_set1_pd(cx);
        let v_res = _mm_set1_pd(res);
        let v_two = _mm_set1_pd(2.0);
        let v_dy2 = _mm_set1_pd(dy2);
        let v_zero = _mm_setzero_pd();
        let v_r = _mm_set1_pd(r);
        let v_scale = _mm_set1_pd(scale);
        let v_cap = _mm_set1_pd(65000.0);
        let v_rmax2 = _mm_set1_pd(rmax2);
        let v_r2 = _mm_set1_pd(r2);
        let mut v_ix = _mm_set_pd((lx0 + 1) as f64, lx0 as f64);
        let mut out_u = [0i32; 4];
        for _ in 0..chunks {
            let v_dx = _mm_sub_pd(_mm_add_pd(v_x0, _mm_mul_pd(v_ix, v_res)), v_cx);
            let d2 = _mm_add_pd(_mm_mul_pd(v_dx, v_dx), v_dy2);
            let mask = _mm_movemask_pd(_mm_cmplt_pd(d2, v_rmax2));
            if mask != 0 {
                let u_f = _mm_min_pd(_mm_mul_pd(_mm_max_pd(_mm_sub_pd(_mm_sqrt_pd(d2), v_r), v_zero), v_scale), v_cap);
                let gt_r = _mm_cmpgt_pd(d2, v_r2);
                let u_i = _mm_cvttpd_epi32(_mm_and_pd(u_f, gt_r));
                unsafe { _mm_storeu_si128(out_u.as_mut_ptr() as *mut __m128i, u_i); }
                let base = row + ix;
                if (mask & 1) != 0 {
                    let u = out_u[0] as u16;
                    if u < dst[base] { dst[base] = u; }
                }
                if (mask & 2) != 0 {
                    let u = out_u[1] as u16;
                    if u < dst[base + 1] { dst[base + 1] = u; }
                }
            }
            v_ix = _mm_add_pd(v_ix, v_two);
            ix += 2;
        }
    }
    if ix <= lx1 {
        stamp_min_disk_row_scalar(dst, row, ix, lx1, x0_mm, cx, dy2, res, r, scale, rmax2, r2);
    }
}

/// Element-wise `acc[i] = acc[i].min(vals[i])` over 8 `u16` lanes (128-bit NEON / baseline SSE2).
#[inline(always)]
pub fn min8_u16(acc: &mut [u16; 8], vals: &[u16; 8]) {
    #[cfg(target_arch = "aarch64")]
    // SAFETY: NEON is baseline on aarch64.
    unsafe {
        min8_u16_neon(acc, vals);
        return;
    }
    #[cfg(target_arch = "x86_64")]
    // SAFETY: SSE2 is baseline on x86_64.
    unsafe {
        min8_u16_sse2(acc, vals);
        return;
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    for i in 0..8 {
        if vals[i] < acc[i] {
            acc[i] = vals[i];
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[inline]
unsafe fn min8_u16_neon(acc: &mut [u16; 8], vals: &[u16; 8]) {
    use std::arch::aarch64::*;
    let a = unsafe { vld1q_u16(acc.as_ptr()) };
    let b = unsafe { vld1q_u16(vals.as_ptr()) };
    unsafe { vst1q_u16(acc.as_mut_ptr(), vminq_u16(a, b)) };
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
#[inline]
unsafe fn min8_u16_sse2(acc: &mut [u16; 8], vals: &[u16; 8]) {
    use std::arch::x86_64::*;
    let a = unsafe { _mm_loadu_si128(acc.as_ptr() as *const __m128i) };
    let b = unsafe { _mm_loadu_si128(vals.as_ptr() as *const __m128i) };
    // Exact unsigned u16 min in 2 baseline SSE2 ops: a - max(a - b, 0) = min(a, b).
    let m = _mm_sub_epi16(a, _mm_subs_epu16(a, b));
    unsafe { _mm_storeu_si128(acc.as_mut_ptr() as *mut __m128i, m) };
}

/// Sum a contiguous slice of `u16` values into `u32` using NEON (`vaddlvq_u16` / `vaddlv_u16`) or SSE2.
#[inline]
pub fn sum_u16(s: &[u16]) -> u32 {
    #[cfg(target_arch = "aarch64")]
    // SAFETY: NEON is baseline on aarch64.
    unsafe {
        return sum_u16_neon(s);
    }
    #[cfg(target_arch = "x86_64")]
    // SAFETY: SSE2 is baseline on x86_64.
    unsafe {
        return sum_u16_sse2(s);
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    s.iter().map(|&v| v as u32).sum()
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[inline]
unsafe fn sum_u16_neon(s: &[u16]) -> u32 {
    use std::arch::aarch64::*;
    let n = s.len();
    let mut acc = 0u32;
    let mut i = 0usize;
    while i + 8 <= n {
        let v = unsafe { vld1q_u16(s.as_ptr().add(i)) };
        acc += vaddlvq_u16(v);
        i += 8;
    }
    if i + 4 <= n {
        let v = unsafe { vld1_u16(s.as_ptr().add(i)) };
        acc += vaddlv_u16(v);
        i += 4;
    }
    while i < n {
        acc += s[i] as u32;
        i += 1;
    }
    acc
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
#[inline]
unsafe fn sum_u16_sse2(s: &[u16]) -> u32 {
    use std::arch::x86_64::*;
    let n = s.len();
    let mut acc = 0u32;
    let mut i = 0usize;
    if n >= 8 {
        let zero = _mm_setzero_si128();
        let mut vacc = _mm_setzero_si128();
        while i + 8 <= n {
            let v = unsafe { _mm_loadu_si128(s.as_ptr().add(i) as *const __m128i) };
            let lo = _mm_unpacklo_epi16(v, zero);
            let hi = _mm_unpackhi_epi16(v, zero);
            vacc = _mm_add_epi32(vacc, _mm_add_epi32(lo, hi));
            i += 8;
        }
        let mut tmp = [0u32; 4];
        unsafe { _mm_storeu_si128(tmp.as_mut_ptr() as *mut __m128i, vacc) };
        acc = tmp[0] + tmp[1] + tmp[2] + tmp[3];
    }
    while i < n {
        acc += s[i] as u32;
        i += 1;
    }
    acc
}

/// SIMD 3-4 chamfer vertical+diagonal row relaxation over `u16`:
/// for each `x in 1..ww - 1`: `cur[x] = cur[x].min(adj[x] + 3).min(adj[x - 1] + 4).min(adj[x + 1] + 4)`.
/// Caller guarantees `cur.len() == ww`, `adj.len() == ww`, `ww >= 3`, and values `<= u16::MAX - 4`.
#[inline]
pub fn chamfer_row_u16(cur: &mut [u16], adj: &[u16]) {
    let ww = cur.len();
    debug_assert_eq!(adj.len(), ww);
    if ww < 3 {
        return;
    }
    #[cfg(target_arch = "aarch64")]
    // SAFETY: NEON is baseline on aarch64.
    unsafe {
        chamfer_row_u16_neon(cur, adj);
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 checked at runtime.
            unsafe { chamfer_row_u16_avx2(cur, adj) };
            return;
        }
        // SAFETY: SSE2 is baseline on x86_64.
        unsafe { chamfer_row_u16_sse2(cur, adj) };
        return;
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    chamfer_row_u16_scalar(cur, adj, 1, ww - 1);
}

#[inline]
fn chamfer_row_u16_scalar(cur: &mut [u16], adj: &[u16], start: usize, end: usize) {
    for x in start..end {
        let m = (adj[x] + 3).min(adj[x - 1] + 4).min(adj[x + 1] + 4);
        if m < cur[x] {
            cur[x] = m;
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn chamfer_row_u16_neon(cur: &mut [u16], adj: &[u16]) {
    use std::arch::aarch64::*;
    let end = cur.len() - 1;
    let v3 = vdupq_n_u16(3);
    let v4 = vdupq_n_u16(4);
    let mut x = 1usize;
    let cptr = cur.as_mut_ptr();
    let aptr = adj.as_ptr();
    while x + 8 <= end {
        let vc = unsafe { vld1q_u16(cptr.add(x)) };
        let al = unsafe { vld1q_u16(aptr.add(x - 1)) };
        let am = unsafe { vld1q_u16(aptr.add(x)) };
        let ar = unsafe { vld1q_u16(aptr.add(x + 1)) };
        let m = vminq_u16(vc, vminq_u16(vaddq_u16(am, v3), vaddq_u16(vminq_u16(al, ar), v4)));
        unsafe { vst1q_u16(cptr.add(x), m) };
        x += 8;
    }
    if x < end {
        chamfer_row_u16_scalar(cur, adj, x, end);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
#[inline]
unsafe fn min_epu16_sse2(a: std::arch::x86_64::__m128i, b: std::arch::x86_64::__m128i) -> std::arch::x86_64::__m128i {
    use std::arch::x86_64::*;
    _mm_sub_epi16(a, _mm_subs_epu16(a, b))
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn chamfer_row_u16_sse2(cur: &mut [u16], adj: &[u16]) {
    use std::arch::x86_64::*;
    let end = cur.len() - 1;
    let v3 = _mm_set1_epi16(3);
    let v4 = _mm_set1_epi16(4);
    let mut x = 1usize;
    let cptr = cur.as_mut_ptr();
    let aptr = adj.as_ptr();
    while x + 8 <= end {
        let vc = unsafe { _mm_loadu_si128(cptr.add(x) as *const __m128i) };
        let al = unsafe { _mm_loadu_si128(aptr.add(x - 1) as *const __m128i) };
        let am = unsafe { _mm_loadu_si128(aptr.add(x) as *const __m128i) };
        let ar = unsafe { _mm_loadu_si128(aptr.add(x + 1) as *const __m128i) };
        let diag = _mm_add_epi16(unsafe { min_epu16_sse2(al, ar) }, v4);
        let up = _mm_add_epi16(am, v3);
        let m = unsafe { min_epu16_sse2(vc, min_epu16_sse2(up, diag)) };
        unsafe { _mm_storeu_si128(cptr.add(x) as *mut __m128i, m) };
        x += 8;
    }
    if x < end {
        chamfer_row_u16_scalar(cur, adj, x, end);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn chamfer_row_u16_avx2(cur: &mut [u16], adj: &[u16]) {
    use std::arch::x86_64::*;
    let end = cur.len() - 1;
    let v3 = _mm256_set1_epi16(3);
    let v4 = _mm256_set1_epi16(4);
    let mut x = 1usize;
    let cptr = cur.as_mut_ptr();
    let aptr = adj.as_ptr();
    while x + 16 <= end {
        let vc = unsafe { _mm256_loadu_si256(cptr.add(x) as *const __m256i) };
        let al = unsafe { _mm256_loadu_si256(aptr.add(x - 1) as *const __m256i) };
        let am = unsafe { _mm256_loadu_si256(aptr.add(x) as *const __m256i) };
        let ar = unsafe { _mm256_loadu_si256(aptr.add(x + 1) as *const __m256i) };
        let m = _mm256_min_epu16(vc, _mm256_min_epu16(_mm256_add_epi16(am, v3), _mm256_add_epi16(_mm256_min_epu16(al, ar), v4)));
        unsafe { _mm256_storeu_si256(cptr.add(x) as *mut __m256i, m) };
        x += 16;
    }
    if x < end {
        chamfer_row_u16_scalar(cur, adj, x, end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simd_stamp_seg_row_matches_scalar() {
        let w = 97usize;
        let (mut l1, mut d1a, mut d2a) = (vec![u16::MAX; w], vec![65000u16; w], vec![65000u16; w]);
        let (mut l2, mut d1b, mut d2b) = (l1.clone(), d1a.clone(), d2a.clone());
        let (ax, ay, bx, by) = (0.31, 0.42, 1.87, 0.79);
        let (abx, aby) = (bx - ax, by - ay);
        let inv_l2 = 1.0 / (abx * abx + aby * aby);
        let (hw, offset, res, dmax) = (0.075, 0.01, 0.025, 0.4);
        let rmax = hw + dmax + offset;
        let r0 = hw + offset;
        let pay = 0.55 - ay;
        stamp_seg_row(&mut l1, &mut d1a, &mut d2a, 0, 3, 93, -0.025, ax, pay, res, abx, aby, inv_l2, hw, offset, 64.0 / res, rmax * rmax, r0 * r0, 7);
        stamp_seg_row_scalar(&mut l2, &mut d1b, &mut d2b, 0, 3, 93, -0.025, ax, pay, res, abx, aby, inv_l2, hw, offset, 64.0 / res, rmax * rmax, r0 * r0, 7);
        assert_eq!((l1, d1a, d2a), (l2, d1b, d2b));
    }

    #[test]
    fn simd_stamp_disk_row_matches_scalar() {
        let w = 85usize;
        let (mut l1, mut d1a, mut d2a) = (vec![u16::MAX; w], vec![65000u16; w], vec![65000u16; w]);
        let (mut l2, mut d1b, mut d2b) = (l1.clone(), d1a.clone(), d2a.clone());
        let (cx, dy, res, r, offset, dmax) = (0.91, 0.13, 0.025, 0.15, 0.005, 0.4);
        let rmax = r + dmax + offset;
        let r0 = r + offset;
        stamp_disk_row(&mut l1, &mut d1a, &mut d2a, 0, 2, 82, -0.025, cx, dy * dy, res, r, offset, 64.0 / res, rmax * rmax, r0 * r0, 11);
        stamp_disk_row_scalar(&mut l2, &mut d1b, &mut d2b, 0, 2, 82, -0.025, cx, dy * dy, res, r, offset, 64.0 / res, rmax * rmax, r0 * r0, 11);
        assert_eq!((l1, d1a, d2a), (l2, d1b, d2b));
    }

    #[test]
    fn simd_min8_sum_chamfer_match_scalar() {
        let mut acc = [100u16, 20, 65535, 0, 500, 300, 12, 40000];
        let vals = [99u16, 25, 1000, 1, 500, 299, 65000, 39999];
        let mut expected = acc;
        for i in 0..8 {
            expected[i] = expected[i].min(vals[i]);
        }
        min8_u16(&mut acc, &vals);
        assert_eq!(acc, expected);

        for len in 0..=21 {
            let s: Vec<u16> = (0..len).map(|i| ((i * 7919) % 65000) as u16).collect();
            let exp: u32 = s.iter().map(|&v| v as u32).sum();
            assert_eq!(sum_u16(&s), exp);
        }

        let ww = 53usize;
        let adj: Vec<u16> = (0..ww).map(|i| if i % 7 == 0 { 0 } else { ((i * 13) % 500) as u16 }).collect();
        let mut c1: Vec<u16> = (0..ww).map(|i| if i % 5 == 0 { 0 } else { 30_000 }).collect();
        let mut c2 = c1.clone();
        chamfer_row_u16(&mut c1, &adj);
        chamfer_row_u16_scalar(&mut c2, &adj, 1, ww - 1);
        assert_eq!(c1, c2);
    }
}
