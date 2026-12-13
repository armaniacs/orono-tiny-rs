//! Grayscale conversion and perspective rectification of detected lines for Kibinago.
//!
//! Numeric conventions follow `orono-ocr-web/src/ctc.mjs` (see NOTICE for the upstream and
//! OpenCV attributions): 15-bit BT.601 grayscale, OpenCV-style `warpPerspective` with
//! 5-bit bilinear fixed point, white (255) outside the source image, and `1 - pixel / 255`
//! inversion so that white is `0.0` and black ink is `1.0`.

use crate::backend::{KIBINAGO_FRAME_WIDTH, KIBINAGO_SHORT_SIDE};
use crate::detect::round_half_even;
use crate::types::Orientation;

/// Longest rectified side accepted before a line is treated as unrecognizable.
///
/// Sub-pixel-wide quads would otherwise scale to an unbounded crop.
const MAX_LONG_SIDE: usize = 16_384;

const INTER_TAB: f64 = 32.0;

/// Rectified, padded line crop ready for batching.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RectifiedLine {
    /// Row-major `[dst_h, dst_w]` values in `[0.0, 1.0]`; vertical lines are
    /// `[frames * 16, 64]`, horizontal lines are `[64, frames * 16]`.
    pub data: Vec<f32>,
    pub frames: usize,
}

/// `cv2.cvtColor(RGB2GRAY)` with 15-bit BT.601 coefficients on a tightly packed RGB8 buffer.
pub(crate) fn to_gray(rgb: &[u8]) -> Vec<u8> {
    rgb.as_chunks::<3>()
        .0
        .iter()
        .map(|p| {
            ((9798 * u32::from(p[0]) + 19235 * u32::from(p[1]) + 3735 * u32::from(p[2]) + 16384)
                >> 15) as u8
        })
        .collect()
}

fn length(a: [f32; 2], b: [f32; 2]) -> f32 {
    let x = b[0] - a[0];
    let y = b[1] - a[1];
    (x * x + y * y).sqrt()
}

fn solve(mut matrix: [[f64; 8]; 8], mut rhs: [f64; 8]) -> Option<[f64; 8]> {
    for i in 0..8 {
        let mut pivot = i;
        for j in i + 1..8 {
            if matrix[j][i].abs() > matrix[pivot][i].abs() {
                pivot = j;
            }
        }
        if matrix[pivot][i].abs() < f64::EPSILON * 100.0 {
            return None;
        }
        matrix.swap(i, pivot);
        rhs.swap(i, pivot);
        let inverse = -1.0 / matrix[i][i];
        for j in i + 1..8 {
            let alpha = matrix[j][i] * inverse;
            for k in i + 1..8 {
                matrix[j][k] = alpha.mul_add(matrix[i][k], matrix[j][k]);
            }
            rhs[j] = alpha.mul_add(rhs[i], rhs[j]);
        }
    }
    for i in (0..8).rev() {
        for k in i + 1..8 {
            rhs[i] = (-matrix[i][k]).mul_add(rhs[k], rhs[i]);
        }
        rhs[i] /= matrix[i][i];
    }
    Some(rhs)
}

/// Inverse homography `[ax, bx, cx, ay, by, cy, gx, gy, gz]` mapping the rectified crop
/// back into source coordinates; `None` when the quad is degenerate.
fn projective_map(quad: &[[f32; 2]; 4], width: usize, height: usize) -> Option<[f64; 9]> {
    let us = [0.0f32, (width - 1) as f32, (width - 1) as f32, 0.0];
    let vs = [0.0f32, 0.0, (height - 1) as f32, (height - 1) as f32];
    let mut matrix = [[0f64; 8]; 8];
    let mut rhs = [0f64; 8];
    for (i, &[x, y]) in quad.iter().enumerate() {
        // OpenCV rounds these Point2f products to float32 before promoting to double.
        matrix[i] = [
            f64::from(x),
            f64::from(y),
            1.0,
            0.0,
            0.0,
            0.0,
            f64::from(-x * us[i]),
            f64::from(-y * us[i]),
        ];
        matrix[i + 4] = [
            0.0,
            0.0,
            0.0,
            f64::from(x),
            f64::from(y),
            1.0,
            f64::from(-x * vs[i]),
            f64::from(-y * vs[i]),
        ];
        rhs[i] = f64::from(us[i]);
        rhs[i + 4] = f64::from(vs[i]);
    }
    let [a, b, c, d, e, f0, g, h] = solve(matrix, rhs)?;
    invert_homography([a, b, c, d, e, f0, g, h])
}

/// Inverts a projective transform given its first eight coefficients
/// `[a, b, c, d, e, f, g, h]` (the ninth is 1).
///
/// Returns `None` when the matrix is singular or the inverse is not finite: a
/// subnormal determinant makes `1 / determinant` overflow to infinity, which
/// would silently map pixels to bogus coordinates instead of failing.
fn invert_homography([a, b, c, d, e, f0, g, h]: [f64; 8]) -> Option<[f64; 9]> {
    let cofactors = [
        (-f0).mul_add(h, e),
        c.mul_add(h, -b),
        b.mul_add(f0, -c * e),
        f0.mul_add(g, -d),
        (-c).mul_add(g, a),
        c.mul_add(d, -a * f0),
        d.mul_add(h, -e * g),
        b.mul_add(g, -a * h),
        a.mul_add(e, -b * d),
    ];
    let determinant = c.mul_add(cofactors[6], a.mul_add(cofactors[0], b * cofactors[3]));
    if determinant == 0.0 || !determinant.is_finite() {
        return None;
    }
    let inverse_determinant = 1.0 / determinant;
    if !inverse_determinant.is_finite() {
        return None;
    }
    let inverse = cofactors.map(|v| v * inverse_determinant);
    // A finite determinant and a finite reciprocal do not bound each product:
    // cancellation can leave a tiny determinant next to a huge cofactor.
    inverse.iter().all(|v| v.is_finite()).then_some(inverse)
}

/// Whether `quad` cannot be rectified: a non-finite coordinate (`NaN.max(2.0)` would
/// otherwise yield a bogus 2-pixel crop) or a singular homography.
///
/// A quad that is merely too long for [`MAX_LONG_SIDE`] is not degenerate; it is
/// reported by [`crop_dims`] returning `None`.
pub(crate) fn is_degenerate(quad: &[[f32; 2]; 4], orientation: Orientation) -> bool {
    if quad.iter().flatten().any(|v| !v.is_finite()) {
        return true;
    }
    match crop_dims(quad, orientation) {
        Some((cw, ch)) => projective_map(quad, cw, ch).is_none(),
        None => false,
    }
}

fn bilinear_fixed(gray: &[u8], width: usize, height: usize, sx: i64, sy: i64) -> u32 {
    let fx = (sx & 31) as u32;
    let fy = (sy & 31) as u32;
    let x = sx >> 5;
    let y = sy >> 5;
    let read = |xx: i64, yy: i64| -> u32 {
        if xx < 0 || xx >= width as i64 || yy < 0 || yy >= height as i64 {
            255
        } else {
            u32::from(gray[yy as usize * width + xx as usize])
        }
    };
    let dx = 32 - fx;
    let dy = 32 - fy;
    (read(x, y) * dx * dy
        + read(x + 1, y) * fx * dy
        + read(x, y + 1) * dx * fy
        + read(x + 1, y + 1) * fx * fy
        + 512)
        >> 10
}

fn near_tie(v: f64) -> bool {
    (v - v.floor() - 0.5).abs() < 1e-8
}

/// Rectified crop size `(width, height)` before frame padding, without allocating.
///
/// Returns `None` when the quad would require a crop longer than [`MAX_LONG_SIDE`].
fn crop_dims(quad: &[[f32; 2]; 4], orientation: Orientation) -> Option<(usize, usize)> {
    let [a, b, c, d] = *quad;
    let w = (length(a, b) + length(d, c)) / 2.0;
    let h = (length(a, d) + length(b, c)) / 2.0;
    let vertical = orientation == Orientation::Vertical;
    let denominator = f64::from(if vertical { w } else { h }).max(1e-6);
    let scale = (KIBINAGO_SHORT_SIDE as f64 / denominator) as f32;
    let scaled = |v: f32| round_half_even(f64::from(v * scale));
    let (cw_f, ch_f) = (scaled(w).max(2.0), scaled(h).max(2.0));
    if !(cw_f.is_finite() && ch_f.is_finite())
        || cw_f > MAX_LONG_SIDE as f64
        || ch_f > MAX_LONG_SIDE as f64
    {
        return None;
    }
    Some((cw_f as usize, ch_f as usize))
}

/// Frame count [`rectify_line`] would produce for `quad`, computed without allocating.
pub(crate) fn crop_frames(quad: &[[f32; 2]; 4], orientation: Orientation) -> Option<usize> {
    let (cw, ch) = crop_dims(quad, orientation)?;
    let long = if orientation == Orientation::Vertical {
        ch
    } else {
        cw
    };
    Some(long.div_ceil(KIBINAGO_FRAME_WIDTH))
}

/// Warps and pads one grayscale crop to the recognizer's directional 16-pixel bucket.
///
/// Returns `None` when the quad is degenerate or would require a crop longer than
/// [`MAX_LONG_SIDE`].
pub(crate) fn rectify_line(
    gray: &[u8],
    width: usize,
    height: usize,
    quad: &[[f32; 2]; 4],
    orientation: Orientation,
) -> Option<RectifiedLine> {
    if quad.iter().flatten().any(|v| !v.is_finite()) {
        return None;
    }
    let (cw, ch) = crop_dims(quad, orientation)?;
    let vertical = orientation == Orientation::Vertical;
    let frames = (if vertical { ch } else { cw }).div_ceil(KIBINAGO_FRAME_WIDTH);
    let (dst_w, dst_h) = if vertical {
        (KIBINAGO_SHORT_SIDE, frames * KIBINAGO_FRAME_WIDTH)
    } else {
        (frames * KIBINAGO_FRAME_WIDTH, KIBINAGO_SHORT_SIDE)
    };
    let mut data = vec![0f32; dst_h * dst_w];

    let [ax, bx, cx, ay, by, cy, gx, gy, gz] = projective_map(quad, cw, ch)?;
    // OpenCV's perspective warp computes a new origin per 1,024-pixel tile.
    let tile_width = (1024 / ch.min(16)).min(cw);
    let (x_limit, y_limit) = (cw.min(dst_w), ch.min(dst_h));
    for y in 0..y_limit {
        let yf = y as f64;
        let mut origin = 0;
        while origin < x_limit {
            let of = origin as f64;
            let base_x = ax.mul_add(of, bx * yf) + cx;
            let base_y = ay.mul_add(of, by * yf) + cy;
            let base_w = gx.mul_add(of, gy * yf) + gz;
            let limit = tile_width.min(x_limit - origin);
            for x in 0..limit {
                let xf = x as f64;
                let denominator = gx * xf + base_w;
                let w_inv = if denominator != 0.0 {
                    INTER_TAB / denominator
                } else {
                    0.0
                };
                let mut xx = (ax * xf + base_x) * w_inv;
                let mut yy = (ay * xf + base_y) * w_inv;
                if near_tie(xx) || near_tie(yy) {
                    let w = gx.mul_add(xf, base_w);
                    let factor = if w != 0.0 { INTER_TAB / w } else { 0.0 };
                    xx = ax.mul_add(xf, base_x) * factor;
                    yy = ay.mul_add(xf, base_y) * factor;
                }
                let pixel = bilinear_fixed(
                    gray,
                    width,
                    height,
                    round_half_even(xx) as i64,
                    round_half_even(yy) as i64,
                );
                data[y * dst_w + origin + x] = 1.0 - pixel as f32 / 255.0;
            }
            origin += tile_width;
        }
    }
    Some(RectifiedLine { data, frames })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> [[f32; 2]; 4] {
        [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
    }

    #[test]
    fn gray_uses_bt601_fixed_point_coefficients() {
        assert_eq!(to_gray(&[0, 0, 0]), vec![0]);
        assert_eq!(to_gray(&[255, 255, 255]), vec![255]);
        assert_eq!(to_gray(&[255, 0, 0]), vec![76]);
        assert_eq!(to_gray(&[0, 255, 0]), vec![150]);
        assert_eq!(to_gray(&[0, 0, 255]), vec![29]);
    }

    #[test]
    fn frames_round_the_long_side_up_to_sixteen_pixels() {
        let gray = vec![255u8; 200 * 100];
        for (long, frames) in [
            (1.0, 1),
            (2.0, 1),
            (16.0, 1),
            (17.0, 2),
            (64.0, 4),
            (65.0, 5),
        ] {
            let r = rectify_line(
                &gray,
                200,
                100,
                &rect(0.0, 0.0, long, 64.0),
                Orientation::Horizontal,
            )
            .unwrap();
            assert_eq!(r.frames, frames, "long side {long}");
            assert_eq!(r.data.len(), 64 * frames * 16);
            assert!(
                r.data.iter().all(|v| *v == 0.0),
                "white must normalize to 0.0"
            );
        }
    }

    #[test]
    fn horizontal_crop_has_variable_width_and_zero_padding() {
        let gray = vec![0u8; 100 * 100];
        let r = rectify_line(
            &gray,
            100,
            100,
            &rect(0.0, 0.0, 40.0, 64.0),
            Orientation::Horizontal,
        )
        .unwrap();
        assert_eq!(r.frames, 3);
        let dst_w = 48;
        assert_eq!(
            r.data[10 * dst_w + 10],
            1.0,
            "black ink inside the crop is 1.0"
        );
        assert_eq!(r.data[10 * dst_w + 45], 0.0, "padding past the crop is 0.0");
    }

    #[test]
    fn vertical_crop_has_variable_height_and_zero_padding() {
        let gray = vec![0u8; 100 * 100];
        let r = rectify_line(
            &gray,
            100,
            100,
            &rect(0.0, 0.0, 64.0, 40.0),
            Orientation::Vertical,
        )
        .unwrap();
        assert_eq!(r.frames, 3);
        assert_eq!(r.data.len(), 48 * 64);
        assert_eq!(r.data[10 * 64 + 10], 1.0);
        assert_eq!(r.data[45 * 64 + 10], 0.0);
    }

    #[test]
    fn samples_outside_the_source_image_are_white() {
        let gray = vec![0u8; 10 * 10];
        let r = rectify_line(
            &gray,
            10,
            10,
            &rect(50.0, 50.0, 90.0, 114.0),
            Orientation::Horizontal,
        )
        .unwrap();
        assert!(r.data.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn rotated_quad_is_rectified_upright() {
        // A black horizontal bar rotated by 90 degrees must become a bar spanning the full
        // rectified width at the same rows.
        let mut gray = vec![255u8; 100 * 100];
        for y in 10..90 {
            for x in 40..60 {
                gray[y * 100 + x] = 0;
            }
        }
        // Quad corners walk the vertical bar so that the quad's long edge is vertical.
        let quad = [[60.0, 10.0], [60.0, 90.0], [40.0, 90.0], [40.0, 10.0]];
        let r = rectify_line(&gray, 100, 100, &quad, Orientation::Horizontal).unwrap();
        let dst_w = r.frames * 16;
        let dark = r.data.iter().filter(|v| **v > 0.5).count();
        assert!(dark > 64 * 80 * 7 / 10, "dark={dark} of {}", 64 * dst_w);
    }

    #[test]
    fn degenerate_and_sub_pixel_quads_do_not_panic() {
        let gray = vec![255u8; 20 * 20];
        let point = [[5.0, 5.0]; 4];
        assert!(rectify_line(&gray, 20, 20, &point, Orientation::Vertical).is_none());
        assert!(is_degenerate(&point, Orientation::Vertical));
        let mut nan = rect(2.0, 2.0, 12.0, 8.0);
        nan[1][0] = f32::NAN;
        assert!(rectify_line(&gray, 20, 20, &nan, Orientation::Horizontal).is_none());
        assert!(is_degenerate(&nan, Orientation::Horizontal));
        let mut inf = rect(2.0, 2.0, 12.0, 8.0);
        inf[2][1] = f32::INFINITY;
        assert!(is_degenerate(&inf, Orientation::Horizontal));
        let collinear = [[0.0, 0.0], [5.0, 5.0], [10.0, 10.0], [15.0, 15.0]];
        assert!(is_degenerate(&collinear, Orientation::Horizontal));
        let hair = [[5.0, 0.0], [5.0001, 0.0], [5.0001, 19.0], [5.0, 19.0]];
        assert!(rectify_line(&gray, 20, 20, &hair, Orientation::Vertical).is_none());
    }

    #[test]
    fn small_but_valid_quads_are_not_degenerate() {
        let gray = vec![255u8; 40 * 40];
        for size in [0.5f32, 1.0, 2.0, 3.0, 10.0] {
            for orientation in [Orientation::Horizontal, Orientation::Vertical] {
                let quad = rect(10.0, 10.0, 10.0 + size, 10.0 + size * 4.0);
                assert!(!is_degenerate(&quad, orientation), "size={size}");
                assert!(
                    rectify_line(&gray, 40, 40, &quad, orientation).is_some(),
                    "size={size}"
                );
            }
        }
    }

    #[test]
    fn regular_quad_matches_projective_identity_mapping() {
        let m = projective_map(&rect(0.0, 0.0, 9.0, 4.0), 10, 5).expect("valid quad");
        assert!(
            (m[0] - 1.0).abs() < 1e-9 && (m[4] - 1.0).abs() < 1e-9 && (m[8] - 1.0).abs() < 1e-9
        );
    }

    #[test]
    fn invert_homography_rejects_a_subnormal_determinant() {
        // [tiny 0 0; 0 tiny 0; 0 0 1] has determinant tiny^2 = 1e-320
        // (subnormal), so 1 / determinant overflows to infinity.
        let tiny = 1e-160f64;
        assert!(!(1.0 / (tiny * tiny)).is_finite());
        assert!(invert_homography([tiny, 0.0, 0.0, 0.0, tiny, 0.0, 0.0, 0.0]).is_none());
    }

    #[test]
    fn invert_homography_of_identity_is_identity() {
        assert_eq!(
            invert_homography([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]),
            Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0])
        );
    }

    #[test]
    fn invert_homography_never_returns_non_finite_entries() {
        // Cancellation makes the determinant tiny while a cofactor stays huge:
        // det = a*e - b*d ~ 2e-16 with cof0 = e = 1e308, so e / det overflows.
        let coefficients = [1e-308, 1.0, 0.0, 1.0 - 1e-16, 1e308, 0.0, 0.0, 0.0];
        let result = invert_homography(coefficients);
        assert!(result.is_none(), "{coefficients:?} -> {result:?}");
    }

    /// Warping with any quad that yields an inverse homography never panics or
    /// produces non-finite pixels, and the inverse stays far below `f64` overflow.
    ///
    /// The 1e100 limit is a margin, not a derived bound: `f64` overflows near 1e308
    /// and inverses of valid `f32` quads were seen only up to the low 1e40s.
    #[test]
    fn extreme_quads_keep_the_inverse_bounded_and_the_warp_finite() {
        let mut state = 0x60_60_60u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((state >> 11) as f64) / ((1u64 << 53) as f64)
        };
        let gray = vec![128u8; 64 * 64];
        let (mut inverted, mut collinear_inverted, mut large_inverted) = (0u32, 0u32, 0u32);
        for _ in 0..4_000 {
            let scale = 10f64.powi((next() * 84.0 - 45.0) as i32);
            let mut quad = [[0f32; 2]; 4];
            for p in &mut quad {
                *p = [
                    ((next() * 2.0 - 1.0) * scale) as f32,
                    ((next() * 2.0 - 1.0) * scale) as f32,
                ];
            }
            let collinear = next() < 0.5;
            if collinear {
                let t = (next() * 1e-7 * scale) as f32;
                quad[2] = [quad[1][0] + (quad[1][0] - quad[0][0]) * 0.5, quad[1][1] + t];
                quad[3] = [quad[0][0] + (quad[1][0] - quad[0][0]) * 0.5, quad[0][1] + t];
            }
            for orientation in [Orientation::Horizontal, Orientation::Vertical] {
                let Some((cw, ch)) = crop_dims(&quad, orientation) else {
                    continue;
                };
                if let Some(m) = projective_map(&quad, cw, ch) {
                    inverted += 1;
                    collinear_inverted += u32::from(collinear);
                    large_inverted += u32::from(scale >= 1e20);
                    assert!(
                        m.iter().all(|v| v.abs() < 1e100),
                        "{quad:?} {orientation:?} -> {m:?}"
                    );
                    let out = rectify_line(&gray, 64, 64, &quad, orientation)
                        .expect("an invertible quad must rectify");
                    assert!(out.data.iter().all(|v| v.is_finite()), "{quad:?}");
                }
            }
        }
        // Floors well below the deterministic counts, so a change that rejects most
        // quads (and silently drops the extreme coverage) fails here.
        assert!(inverted > 2_000, "inverted: {inverted}");
        assert!(
            collinear_inverted > 1_000,
            "collinear: {collinear_inverted}"
        );
        assert!(large_inverted > 500, "large scale: {large_inverted}");
    }

    #[test]
    fn projective_map_output_is_always_finite() {
        for &w in &[1e-30f32, 1.0, 1e6, 1e30, f32::MAX] {
            for &h in &[1e-30f32, 1.0, 1e6, 1e30, f32::MAX] {
                let quad = [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]];
                if let Some(m) = projective_map(&quad, 16, 8) {
                    assert!(m.iter().all(|v| v.is_finite()), "quad {quad:?} -> {m:?}");
                }
            }
        }
    }

    #[test]
    fn degenerate_quads_are_never_rectified() {
        let gray = vec![255u8; 40 * 40];
        let quads = [
            [[5.0, 5.0]; 4],
            [[0.0, 0.0], [5.0, 5.0], [10.0, 10.0], [15.0, 15.0]],
            [[0.0, 0.0], [8.0, 0.0], [8.0, 4.0], [0.0, 4.0]],
        ];
        let mut checked = 0;
        for quad in quads {
            for orientation in [Orientation::Horizontal, Orientation::Vertical] {
                if is_degenerate(&quad, orientation) {
                    checked += 1;
                    assert!(
                        rectify_line(&gray, 40, 40, &quad, orientation).is_none(),
                        "degenerate quad {quad:?} was rectified"
                    );
                }
            }
        }
        assert!(checked >= 2, "the sample must contain degenerate quads");
    }
}
