//! Koume detector input: 1024px letterbox, ImageNet normalization and validity mask.
//!
//! Numeric conventions follow `orono-ocr-web/src/letterbox.mjs` (see NOTICE for the
//! upstream and OpenCV attributions): Python `round` (half to even) for the resized
//! geometry, `cv2.INTER_AREA` resampling, white padding applied *before* normalization,
//! and a nearest-neighbour affine-warp style validity mask.

use crate::error::OronoError;
use crate::parallel::{default_worker_count, for_each_row_chunk_mut};

pub(crate) const IMAGENET_MEAN: [f32; 3] = [0.485, 0.456, 0.406];
pub(crate) const IMAGENET_STD: [f32; 3] = [0.229, 0.224, 0.225];

/// Python 3 `round()`: half to even.
pub(crate) fn round_half_even(v: f64) -> f64 {
    v.round_ties_even()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LetterboxGeometry {
    pub nh: usize,
    pub nw: usize,
    pub scale_x: f64,
    pub scale_y: f64,
}

pub(crate) fn letterbox_geometry(height: usize, width: usize, size: usize) -> LetterboxGeometry {
    let scale = size as f64 / height.max(width) as f64;
    let nh = (round_half_even(height as f64 * scale) as usize).max(1);
    let nw = (round_half_even(width as f64 * scale) as usize).max(1);
    LetterboxGeometry {
        nh,
        nw,
        scale_x: nw as f64 / width as f64,
        scale_y: nh as f64 / height as f64,
    }
}

/// Per-destination coverage taps for OpenCV's area downsampling.
fn axis_taps(src: usize, dst: usize) -> Vec<Vec<(usize, f64)>> {
    let scale = 1.0 / (dst as f64 / src as f64);
    let src_f = src as f64;
    (0..dst)
        .map(|d| {
            let fs1 = d as f64 * scale;
            let fs2 = fs1 + scale;
            let cell = scale.min(src_f - fs1);
            let mut s1 = fs1.ceil() as usize;
            let s2 = (fs2.floor() as usize).min(src - 1);
            s1 = s1.min(s2);
            let mut taps = Vec::new();
            if s1 as f64 - fs1 > 1e-3 {
                taps.push((s1 - 1, (s1 as f64 - fs1) / cell));
            }
            for s in s1..s2 {
                taps.push((s, 1.0 / cell));
            }
            if fs2 - s2 as f64 > 1e-3 {
                taps.push((s2, (fs2 - s2 as f64).min(1.0).min(cell) / cell));
            }
            taps
        })
        .collect()
}

fn resize_integer_area(
    rgb: &[u8],
    width: usize,
    nw: usize,
    nh: usize,
    sx: usize,
    sy: usize,
    workers: usize,
) -> Result<Vec<u8>, OronoError> {
    let mut out = vec![0u8; nw * nh * 3];
    let stride = nw * 3;
    let inv = (1.0 / (sx * sy) as f64) as f32 as f64;
    for_each_row_chunk_mut(&mut out, stride, workers, |first_row, output| {
        for (local_row, row) in output.chunks_mut(stride).enumerate() {
            let y = first_row + local_row;
            for x in 0..nw {
                for c in 0..3 {
                    let mut sum = 0u32;
                    for dy in 0..sy {
                        for dx in 0..sx {
                            sum += u32::from(rgb[((y * sy + dy) * width + x * sx + dx) * 3 + c]);
                        }
                    }
                    row[x * 3 + c] = if sx == 2 && sy == 2 {
                        ((sum + 2) >> 2) as u8
                    } else {
                        round_half_even((sum as f64 * inv) as f32 as f64) as u8
                    };
                }
            }
        }
    })?;
    Ok(out)
}

fn linear_area_taps(source: usize, target: usize) -> Vec<(usize, usize, i32, i32)> {
    let inv = target as f64 / source as f64;
    (0..target)
        .map(|d| {
            let s = (source - 1).min((d as f64 * (1.0 / inv)).floor() as usize);
            let mut f = (d as f64 + 1.0 - (s as f64 + 1.0) * inv) as f32;
            f = if f > 0.0 && s + 1 < source {
                f - f.floor()
            } else {
                0.0
            };
            (
                s,
                (source - 1).min(s + 1),
                round_half_even(f64::from(1.0 - f) * 2048.0) as i32,
                round_half_even(f64::from(f) * 2048.0) as i32,
            )
        })
        .collect()
}

fn resize_linear_area(
    rgb: &[u8],
    width: usize,
    height: usize,
    nw: usize,
    nh: usize,
    workers: usize,
) -> Result<Vec<u8>, OronoError> {
    let tx = linear_area_taps(width, nw);
    let ty = linear_area_taps(height, nh);
    let mut out = vec![0u8; nw * nh * 3];
    let stride = nw * 3;
    let px = |y: usize, x: usize, c: usize| i32::from(rgb[(y * width + x) * 3 + c]);
    for_each_row_chunk_mut(&mut out, stride, workers, |first_row, output| {
        for (local_row, row) in output.chunks_mut(stride).enumerate() {
            let y = first_row + local_row;
            let (y0, y1, wy0, wy1) = ty[y];
            for (x, &(x0, x1, wx0, wx1)) in tx.iter().enumerate() {
                for c in 0..3 {
                    let a = px(y0, x0, c) * wx0 + px(y0, x1, c) * wx1;
                    let b = px(y1, x0, c) * wx0 + px(y1, x1, c) * wx1;
                    let v = (((wy0 * (a >> 4)) >> 16) + ((wy1 * (b >> 4)) >> 16) + 2) >> 2;
                    row[x * 3 + c] = v.clamp(0, 255) as u8;
                }
            }
        }
    })?;
    Ok(out)
}

/// Number of horizontal-pass rows cached per worker while streaming fractional
/// area downscales.
///
/// Sized from the actual vertical tap count of the resize (see
/// [`resize_area_streaming`]): a fixed small cache collides as soon as the
/// downscale ratio exceeds it, recomputing the same source rows. Evicted rows
/// are simply recomputed because the horizontal pass is a pure function of
/// `(rgb, y)`.
fn cache_rows_for(ty: &[Vec<(usize, f64)>]) -> usize {
    ty.iter().map(Vec::len).max().unwrap_or(1).max(1)
}

/// Computes one horizontal-pass row (`tx` applied to source row `y`) with the exact
/// f64-accumulation / f32-rounding order of the original full-height pass.
fn compute_horizontal_row(
    rgb: &[u8],
    width: usize,
    tx: &[Vec<(usize, f64)>],
    y: usize,
    stride: usize,
    row: &mut [f32],
) {
    row[..stride].fill(0.0);
    for (x, taps) in tx.iter().enumerate() {
        let offset = x * 3;
        for &(sx, weight) in taps {
            let w = f64::from(weight as f32);
            let a = (y * width + sx) * 3;
            for c in 0..3 {
                row[offset + c] = (f64::from(row[offset + c]) + f64::from(rgb[a + c]) * w) as f32;
            }
        }
    }
}

/// Non-integer downscale path: streams `ty[y]`-referenced source rows through a
/// small per-worker horizontal-row cache instead of materializing `height * nw * 3`
/// f32 values. `on_horizontal_row` is a no-op in production and lets tests observe
/// which source rows are computed.
fn resize_area_streaming(
    rgb: &[u8],
    width: usize,
    height: usize,
    nw: usize,
    nh: usize,
    workers: usize,
    on_horizontal_row: impl Fn(usize) + Sync,
) -> Result<Vec<u8>, OronoError> {
    let tx = axis_taps(width, nw);
    let ty = axis_taps(height, nh);
    let stride = nw * 3;
    // One slot per source row a single output row can tap, so consecutive
    // output rows reuse their overlapping window instead of thrashing.
    let cache_rows = cache_rows_for(&ty);
    let mut out = vec![0u8; nh * stride];
    for_each_row_chunk_mut(&mut out, stride, workers, |first_row, output| {
        let mut cache = vec![0f32; cache_rows * stride];
        let mut cache_keys = vec![None::<usize>; cache_rows];
        let mut row = vec![0f32; stride];
        for (local_row, out_row) in output.chunks_mut(stride).enumerate() {
            let y = first_row + local_row;
            row.fill(0.0);
            for &(sy, weight) in &ty[y] {
                let slot = sy % cache_rows;
                if cache_keys[slot] != Some(sy) {
                    let start = slot * stride;
                    compute_horizontal_row(
                        rgb,
                        width,
                        &tx,
                        sy,
                        stride,
                        &mut cache[start..start + stride],
                    );
                    cache_keys[slot] = Some(sy);
                    on_horizontal_row(sy);
                }
                let w = weight as f32;
                let start = slot * stride;
                for x in 0..stride {
                    row[x] += cache[start + x] * w;
                }
            }
            for (x, pixel) in out_row.iter_mut().enumerate() {
                *pixel = round_half_even(f64::from(row[x])).clamp(0.0, 255.0) as u8;
            }
        }
    })?;
    Ok(out)
}

/// RGB8 resize with the 8-bit `cv2.INTER_AREA` branches.
fn resize_area_rgb(
    rgb: &[u8],
    width: usize,
    height: usize,
    nw: usize,
    nh: usize,
    workers: usize,
) -> Result<Vec<u8>, OronoError> {
    if nw > width || nh > height {
        return resize_linear_area(rgb, width, height, nw, nh, workers);
    }
    if width.is_multiple_of(nw) && height.is_multiple_of(nh) {
        return resize_integer_area(rgb, width, nw, nh, width / nw, height / nh, workers);
    }
    resize_area_streaming(rgb, width, height, nw, nh, workers, |_| {})
}

pub(crate) struct DetectorInputs {
    /// NCHW `[1, 3, size, size]`.
    pub x: Vec<f32>,
    /// `[1, size, size]`.
    pub valid: Vec<bool>,
    pub geometry: LetterboxGeometry,
}

/// Builds the detector tensors from a tightly packed RGB8 buffer.
pub(crate) fn build_detector_inputs(
    rgb: &[u8],
    width: usize,
    height: usize,
    size: usize,
) -> Result<DetectorInputs, OronoError> {
    build_detector_inputs_with_workers(rgb, width, height, size, default_worker_count())
}

fn build_detector_inputs_with_workers(
    rgb: &[u8],
    width: usize,
    height: usize,
    size: usize,
    workers: usize,
) -> Result<DetectorInputs, OronoError> {
    if width.checked_mul(height).and_then(|n| n.checked_mul(3)) != Some(rgb.len()) {
        return Err(OronoError::Inference(format!(
            "unexpected rgb buffer length: expected {width}x{height}x3, got {}",
            rgb.len()
        )));
    }
    if width == 0 || height == 0 || size == 0 {
        return Err(OronoError::Inference(format!(
            "detector input requires non-zero dimensions, got {width}x{height} into {size}x{size}"
        )));
    }
    let workers = workers.max(1);
    let geometry = letterbox_geometry(height, width, size);
    let (nh, nw) = (geometry.nh, geometry.nw);
    let small = resize_area_rgb(rgb, width, height, nw, nh, workers)?;

    // Padding is white *before* normalization, so padded pixels become (1 - mean) / std.
    let tables: Vec<Vec<f32>> = (0..3)
        .map(|c| {
            (0..256)
                .map(|v| (v as f32 / 255.0 - IMAGENET_MEAN[c]) / IMAGENET_STD[c])
                .collect()
        })
        .collect();
    let plane = size * size;
    let mut x = vec![0f32; 3 * plane];
    // One scope covers all three colour planes, so the worker budget is split over
    // 3 * size rows. `first_row` is the global row index across the concatenated
    // planes (plane = row / size).
    for_each_row_chunk_mut(&mut x, size, workers, |first_row, output| {
        for (local_row, row) in output.chunks_mut(size).enumerate() {
            let global_row = first_row + local_row;
            let c = global_row / size;
            let source_row = global_row % size;
            let table = &tables[c];
            // nh, nw <= size by construction (see `letterbox_geometry`), so the content
            // rectangle always fits the canvas; everything outside it is white padding.
            for (col, value) in row.iter_mut().enumerate() {
                *value = if source_row < nh && col < nw {
                    table[usize::from(small[(source_row * nw + col) * 3 + c])]
                } else {
                    table[255]
                };
            }
        }
    })?;

    // warpAffine INTER_NEAREST rounds the inverse coordinate at 10-bit precision.
    // The valid rectangle is a subset of the content rectangle (nh x nw): on upscale
    // the trailing destination pixels map past the last source pixel and are invalid
    // even though they hold resized content.
    let inverse_x = 1.0 / f64::from(geometry.scale_x as f32);
    let inverse_y = 1.0 / f64::from(geometry.scale_y as f32);
    let inside = |p: usize, inverse: f64, length: usize| {
        let scaled = round_half_even(p as f64 * inverse * 1024.0) as i64;
        ((scaled + 512) >> 10) < length as i64
    };
    let mut valid_width = 0;
    let mut valid_height = 0;
    while valid_width < size && inside(valid_width, inverse_x, width) {
        valid_width += 1;
    }
    while valid_height < size && inside(valid_height, inverse_y, height) {
        valid_height += 1;
    }
    let mut valid = vec![false; plane];
    // Contiguous row-prefix fill: this is memset-like work, so it stays serial and
    // the function keeps a single thread scope for the whole page.
    for row in valid.chunks_mut(size).take(valid_height) {
        row[..valid_width].fill(true);
    }
    Ok(DetectorInputs { x, valid, geometry })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_buffer_with_wrong_length_is_rejected_without_worker_panic() {
        for len in [0usize, 4 * 3 * 3 - 1, 4 * 3 * 3 + 1] {
            let rgb = vec![0u8; len];
            let result = build_detector_inputs(&rgb, 4, 3, 64);
            assert!(matches!(result, Err(OronoError::Inference(_))), "len={len}");
        }
        assert!(build_detector_inputs(&[0u8; 4 * 3 * 3], 4, 3, 64).is_ok());
    }

    #[test]
    fn zero_sized_inputs_are_rejected_instead_of_dividing_by_zero() {
        for (width, height, size) in [
            (0usize, 0usize, 1024usize),
            (0, 4, 64),
            (4, 0, 64),
            (4, 4, 0),
        ] {
            let result = build_detector_inputs(&[], width, height, size);
            assert!(
                matches!(result, Err(OronoError::Inference(_))),
                "{width}x{height} into {size}"
            );
        }
    }

    /// FNV-1a over raw bytes, used to pin whole-buffer outputs bit for bit.
    fn fnv1a(bytes: impl IntoIterator<Item = u8>) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash
    }

    fn hash_f32(values: &[f32]) -> u64 {
        fnv1a(values.iter().flat_map(|v| v.to_bits().to_le_bytes()))
    }

    fn hash_u8(values: &[u8]) -> u64 {
        fnv1a(values.iter().copied())
    }

    fn hash_bool(values: &[bool]) -> u64 {
        fnv1a(values.iter().map(|v| u8::from(*v)))
    }

    fn patterned_rgb(width: usize, height: usize, step: usize, offset: usize) -> Vec<u8> {
        (0..width * height * 3)
            .map(|i| ((i * step + offset) % 256) as u8)
            .collect()
    }

    #[test]
    fn round_half_even_matches_python_round() {
        assert_eq!(round_half_even(0.5), 0.0);
        assert_eq!(round_half_even(1.5), 2.0);
        assert_eq!(round_half_even(2.5), 2.0);
        assert_eq!(round_half_even(2.4), 2.0);
        assert_eq!(round_half_even(2.6), 3.0);
    }

    #[test]
    fn geometry_covers_portrait_landscape_square_upscale_and_downscale() {
        let g = letterbox_geometry(2000, 1000, 1024);
        assert_eq!((g.nh, g.nw), (1024, 512));
        let g = letterbox_geometry(1000, 2000, 1024);
        assert_eq!((g.nh, g.nw), (512, 1024));
        let g = letterbox_geometry(1024, 1024, 1024);
        assert_eq!((g.nh, g.nw), (1024, 1024));
        let g = letterbox_geometry(1, 1, 1024);
        assert_eq!((g.nh, g.nw), (1024, 1024));
        let g = letterbox_geometry(50, 4000, 1024);
        assert_eq!((g.nh, g.nw), (13, 1024));
        // 1025 * 1024/2050 = 512.5 -> half to even = 512
        let g = letterbox_geometry(1025, 2050, 1024);
        assert_eq!(g.nh, 512);
    }

    #[test]
    fn padding_is_normalized_white_and_valid_mask_matches_content() {
        let (w, h) = (1024usize, 512usize);
        let rgb = vec![0u8; w * h * 3];
        let inputs = build_detector_inputs(&rgb, w, h, 1024).unwrap();
        let plane = 1024 * 1024;
        let white = [
            (1.0 - 0.485) / 0.229,
            (1.0 - 0.456) / 0.224,
            (1.0 - 0.406) / 0.225,
        ];
        for c in 0..3 {
            let pad = inputs.x[c * plane + 600 * 1024 + 10];
            assert!((pad - white[c]).abs() < 1e-5, "channel {c}: {pad}");
            let black = inputs.x[c * plane];
            assert!((black - (0.0 - IMAGENET_MEAN[c]) / IMAGENET_STD[c]).abs() < 1e-5);
        }
        assert!(inputs.valid[511 * 1024 + 1023]);
        assert!(!inputs.valid[512 * 1024]);
        assert_eq!(inputs.valid.iter().filter(|v| **v).count(), 512 * 1024);
    }

    #[test]
    fn area_resize_preserves_uniform_color_in_every_branch() {
        for (w, h, nw, nh) in [
            (4, 4, 2, 2),
            (6, 6, 2, 2),
            (7, 5, 3, 2),
            (2, 2, 5, 5),
            (1, 1, 8, 8),
        ] {
            let rgb = vec![200u8; w * h * 3];
            let out = resize_area_rgb(&rgb, w, h, nw, nh, 4).unwrap();
            assert_eq!(out.len(), nw * nh * 3);
            assert!(
                out.iter().all(|v| (i32::from(*v) - 200).abs() <= 1),
                "{w}x{h}->{nw}x{nh}"
            );
        }
    }

    #[test]
    fn extreme_aspect_and_single_pixel_inputs_do_not_panic() {
        let one = build_detector_inputs(&[10, 20, 30], 1, 1, 1024).unwrap();
        assert!(one.x.iter().all(|v| v.is_finite()));
        let wide = build_detector_inputs(&vec![255u8; 4000 * 50 * 3], 4000, 50, 1024).unwrap();
        assert!(wide.x.iter().all(|v| v.is_finite()));
        assert!(wide.valid.iter().any(|v| *v));
    }

    /// Pins `x`, `valid` and the letterbox geometry for representative shapes so
    /// the thread-scope refactor cannot change a single bit of the output.
    #[test]
    fn build_detector_inputs_matches_golden_for_representative_shapes() {
        // (width, height, expected nh, expected nw, golden x hash, golden valid hash)
        let cases = [
            (
                1024usize,
                512usize,
                512,
                1024,
                0x0a7b_c0b0_4cee_5325,
                0x48e4_31b1_0a6a_2325,
            ),
            (
                1,
                1,
                1024,
                1024,
                0x9c5f_be3c_6502_2325,
                0xe6b5_7e79_e3e6_2325,
            ),
            (
                4000,
                50,
                13,
                1024,
                0x6a8a_253f_6025_ede9,
                0x64c2_a211_8006_d725,
            ),
            (
                1025,
                2050,
                1024,
                512,
                0xbd18_ea6e_6ce4_4873,
                0x4a70_956d_2a6a_2325,
            ),
            (
                1024,
                1024,
                1024,
                1024,
                0x1342_4c1e_c6fa_8325,
                0x4dbf_0b5b_7772_2325,
            ),
        ];
        for (width, height, want_nh, want_nw, want_x, want_valid) in cases {
            let rgb = patterned_rgb(width, height, 37, 11);
            let inputs = build_detector_inputs(&rgb, width, height, 1024).unwrap();
            assert_eq!(
                (inputs.geometry.nh, inputs.geometry.nw),
                (want_nh, want_nw),
                "{width}x{height} geometry"
            );
            assert_eq!(hash_f32(&inputs.x), want_x, "{width}x{height} x");
            assert_eq!(
                hash_bool(&inputs.valid),
                want_valid,
                "{width}x{height} valid"
            );
        }
    }

    /// `rows_per_chunk = size.div_ceil(3)` does not divide `size`, so this
    /// worker count makes the normalization chunk span a colour-plane boundary.
    #[test]
    fn worker_count_three_crosses_plane_boundaries_without_changing_output() {
        let (width, height) = (1024, 512);
        let rgb = patterned_rgb(width, height, 37, 11);
        let inputs = build_detector_inputs_with_workers(&rgb, width, height, 1024, 3).unwrap();
        assert_eq!(hash_f32(&inputs.x), 0x0a7b_c0b0_4cee_5325);
        assert_eq!(hash_bool(&inputs.valid), 0x48e4_31b1_0a6a_2325);
    }

    /// Every worker count, including ones that do not divide the row counts, must
    /// reproduce the single-worker bytes for each resize branch and the plane pass.
    #[test]
    fn output_is_identical_for_every_worker_count() {
        // 1024x512 -> integer 2x2 area; 1500x700 -> fractional area; 300x200 -> linear upscale.
        for (width, height) in [(2048usize, 1024usize), (1500, 700), (300, 200)] {
            let rgb = patterned_rgb(width, height, 37, 11);
            let base = build_detector_inputs_with_workers(&rgb, width, height, 1024, 1).unwrap();
            for workers in [2usize, 3, 4, 8] {
                let got =
                    build_detector_inputs_with_workers(&rgb, width, height, 1024, workers).unwrap();
                assert_eq!(
                    hash_f32(&got.x),
                    hash_f32(&base.x),
                    "{width}x{height} workers={workers} x"
                );
                assert_eq!(got.valid, base.valid, "{width}x{height} workers={workers}");
            }
        }
    }

    /// Independent expectation for the valid extent: a destination index `p` is
    /// valid when the nearest source index `round(p * src / content)` (exact
    /// rational arithmetic, ties away from zero) lies inside the source.
    fn expected_valid_extent(src: usize, content: usize, size: usize) -> usize {
        (0..size)
            .take_while(|&p| {
                (2 * p as u128 * src as u128 + content as u128) / (2 * content as u128)
                    < src as u128
            })
            .count()
    }

    #[test]
    fn valid_rect_matches_independent_computation() {
        // 1x1 -> 1024 is upscaled by 1024: source index 0 covers destination [0, 512).
        let inputs = build_detector_inputs(&[10, 20, 30], 1, 1, 1024).unwrap();
        assert_eq!((inputs.geometry.nh, inputs.geometry.nw), (1024, 1024));
        assert_eq!(inputs.valid.iter().filter(|v| **v).count(), 512 * 512);
        assert!(inputs.valid[511 * 1024 + 511]);
        assert!(!inputs.valid[511 * 1024 + 512]);
        assert!(!inputs.valid[512 * 1024 + 511]);

        for (width, height) in [
            (1usize, 1usize),
            (3, 2),
            (1024, 512),
            (4000, 50),
            (1025, 2050),
        ] {
            let rgb = vec![128u8; width * height * 3];
            let inputs = build_detector_inputs(&rgb, width, height, 1024).unwrap();
            let g = inputs.geometry;
            let (vw, vh) = (
                expected_valid_extent(width, g.nw, 1024),
                expected_valid_extent(height, g.nh, 1024),
            );
            assert!(
                vw <= g.nw && vh <= g.nh,
                "{width}x{height}: valid within content"
            );
            let valid_count = inputs.valid.iter().filter(|v| **v).count();
            assert_eq!(valid_count, vw * vh, "{width}x{height}");
            assert!(inputs.valid[(vh - 1) * 1024 + vw - 1], "{width}x{height}");
        }
    }

    /// OpenCV `ResizeAreaFastVec` rounds the 2x2 box with `(sum + 2) >> 2`
    /// (half up), while the general integer-ratio path rounds with `cvRound`
    /// (half to even). A sum of 2 is the smallest value where they disagree.
    #[test]
    fn two_by_two_fast_path_rounds_half_up_unlike_general_half_even() {
        // 2x2 source, channel sums: R = 2, G = 6, B = 4.
        let rgb = [1, 3, 1, 1, 3, 1, 0, 0, 1, 0, 0, 1];
        let out = resize_integer_area(&rgb, 2, 1, 1, 2, 2, 1).unwrap();
        assert_eq!(out, [1, 2, 1]); // 0.5 -> 1, 1.5 -> 2, 1.0 -> 1
        assert_eq!(round_half_even(2.0 / 4.0), 0.0);
        assert_eq!(round_half_even(6.0 / 4.0), 2.0);
        // The general path keeps half-even: a 1x2 box with sum 1 -> 0.5 -> 0.
        let general = resize_integer_area(&[1, 0, 0, 0, 0, 0], 2, 1, 1, 2, 1, 1).unwrap();
        assert_eq!(general, [0, 0, 0]);
    }

    /// Pins every `resize_area_rgb` branch (integer / non-integer downscale and
    /// upscale) so sharing the worker count cannot change the bytes.
    #[test]
    fn area_resize_matches_golden_in_every_branch() {
        // (width, height, nw, nh, golden output hash)
        let cases = [
            (4usize, 4usize, 2usize, 2usize, 0x7ef9_2c5f_da59_6abd), // integer downscale, 2x2 box
            (6, 6, 2, 2, 0x3870_059c_b776_5e1e),                     // integer downscale, 3x3 box
            (7, 5, 3, 2, 0xca4f_db14_d0d5_5410),                     // fractional downscale
            (10, 10, 3, 3, 0x133c_2e27_fb66_f34c),                   // fractional downscale
            (2, 2, 5, 5, 0x9420_69e3_7ef3_2bdc),                     // upscale
            (1, 1, 8, 8, 0xd7b3_eb10_a358_a525),                     // single-pixel upscale
        ];
        for (width, height, nw, nh, want) in cases {
            let rgb = patterned_rgb(width, height, 53, 7);
            // workers = 1 takes the serial path; 4 exercises chunked scopes.
            for workers in [1usize, 4] {
                let out = resize_area_rgb(&rgb, width, height, nw, nh, workers).unwrap();
                assert_eq!(
                    hash_u8(&out),
                    want,
                    "{width}x{height}->{nw}x{nh} workers={workers}"
                );
            }
        }
    }

    /// Old full-height `horiz` implementation, kept in tests only as the bit-exact
    /// reference for the streaming fractional downscale path.
    fn resize_area_rgb_full_horiz_reference(
        rgb: &[u8],
        width: usize,
        height: usize,
        nw: usize,
        nh: usize,
        workers: usize,
    ) -> Vec<u8> {
        let tx = axis_taps(width, nw);
        let ty = axis_taps(height, nh);
        let stride = nw * 3;
        let mut horiz = vec![0f32; height * stride];
        for_each_row_chunk_mut(&mut horiz, stride, workers, |first_row, output| {
            for (local_row, row) in output.chunks_mut(stride).enumerate() {
                let y = first_row + local_row;
                for (x, taps) in tx.iter().enumerate() {
                    let offset = x * 3;
                    for &(sx, weight) in taps {
                        let w = f64::from(weight as f32);
                        let a = (y * width + sx) * 3;
                        for c in 0..3 {
                            row[offset + c] =
                                (f64::from(row[offset + c]) + f64::from(rgb[a + c]) * w) as f32;
                        }
                    }
                }
            }
        })
        .unwrap();

        let mut out = vec![0u8; nh * stride];
        for_each_row_chunk_mut(&mut out, stride, workers, |first_row, output| {
            let mut row = vec![0f32; stride];
            for (local_row, out_row) in output.chunks_mut(stride).enumerate() {
                let y = first_row + local_row;
                row.fill(0.0);
                for &(sy, weight) in &ty[y] {
                    let w = weight as f32;
                    let offset = sy * stride;
                    for x in 0..stride {
                        row[x] += horiz[offset + x] * w;
                    }
                }
                for (x, pixel) in out_row.iter_mut().enumerate() {
                    *pixel = round_half_even(f64::from(row[x])).clamp(0.0, 255.0) as u8;
                }
            }
        })
        .unwrap();
        out
    }

    fn pseudo_random_rgb(width: usize, height: usize, mut state: u64) -> Vec<u8> {
        let len = width * height * 3;
        let mut rgb = Vec::with_capacity(len);
        for _ in 0..len {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            rgb.push((state >> 33) as u8);
        }
        rgb
    }

    #[test]
    fn fractional_area_resize_matches_full_horiz_reference_across_shapes() {
        // (width, height, nw, nh): all non-integer aspect reductions.
        let fixed_shapes = [
            (7usize, 5usize, 3usize, 2usize),
            (10, 10, 3, 3),
            (100, 37, 64, 23),
            (37, 100, 23, 64),
            (129, 65, 64, 32),
            (33, 29, 31, 28),
            (80, 240, 53, 199),
            (5, 7, 4, 6),
        ];
        let mut shapes: Vec<(usize, usize, usize, usize)> = fixed_shapes.to_vec();
        // Deterministic pseudo-random non-integer downscale shapes.
        let mut state = 0x05ee_d105_u64;
        while shapes.len() < fixed_shapes.len() + 12 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let width = 3 + (state >> 32) as usize % 90;
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let height = 3 + (state >> 32) as usize % 90;
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let nw = 1 + (state >> 32) as usize % width;
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let nh = 1 + (state >> 32) as usize % height;
            if width.is_multiple_of(nw) && height.is_multiple_of(nh) {
                continue;
            }
            shapes.push((width, height, nw, nh));
        }

        for (index, &(width, height, nw, nh)) in shapes.iter().enumerate() {
            let patterns = [
                patterned_rgb(width, height, 53, 7),
                patterned_rgb(width, height, 197, 29),
                pseudo_random_rgb(width, height, 0x105 + index as u64),
            ];
            for rgb in &patterns {
                let expected = resize_area_rgb_full_horiz_reference(rgb, width, height, nw, nh, 4);
                for workers in [1usize, 2, 3, 4, 8] {
                    let got = resize_area_rgb(rgb, width, height, nw, nh, workers).unwrap();
                    assert_eq!(
                        got, expected,
                        "{width}x{height}->{nw}x{nh} workers={workers}"
                    );
                }
            }
        }
    }

    #[test]
    fn fractional_streaming_computes_only_vertical_tap_source_rows() {
        use std::collections::BTreeSet;
        use std::sync::Mutex;

        let (width, height, nw, nh) = (101usize, 300usize, 64usize, 280usize);
        let rgb = pseudo_random_rgb(width, height, 0x105);
        let ty = axis_taps(height, nh);
        let needed: BTreeSet<usize> = ty.iter().flatten().map(|&(sy, _)| sy).collect();

        for workers in [1usize, 4] {
            let calls = Mutex::new(Vec::<usize>::new());
            let out = resize_area_streaming(&rgb, width, height, nw, nh, workers, |sy| {
                calls.lock().unwrap().push(sy);
            })
            .unwrap();
            let calls = calls.into_inner().unwrap();
            let computed: BTreeSet<usize> = calls.iter().copied().collect();
            assert_eq!(
                computed, needed,
                "workers={workers}: only rows referenced by ty may be computed"
            );
            assert!(
                calls.len() <= needed.len() * 2,
                "workers={workers}: cache should avoid per-output-row full recomputation, got {} calls for {} rows",
                calls.len(),
                needed.len()
            );
            assert_eq!(
                out,
                resize_area_rgb_full_horiz_reference(&rgb, width, height, nw, nh, 4),
                "workers={workers}"
            );
        }
    }

    /// The valid mask must be exactly the content rectangle: every true element
    /// lies inside `[0..=max_row] x [0..=max_col]` and the element right after
    /// each boundary is false.
    #[test]
    fn valid_mask_boundary_is_exactly_after_content() {
        let size = 1024;
        for (width, height) in [(1024usize, 512usize), (4000, 50), (1025, 2050), (1, 1)] {
            let rgb = vec![128u8; width * height * 3];
            let inputs = build_detector_inputs(&rgb, width, height, size).unwrap();
            let mut max_row = 0;
            let mut max_col = 0;
            for y in 0..size {
                for x in 0..size {
                    if inputs.valid[y * size + x] {
                        max_row = max_row.max(y);
                        max_col = max_col.max(x);
                    }
                }
            }
            assert_eq!(
                inputs.valid.iter().filter(|v| **v).count(),
                (max_row + 1) * (max_col + 1),
                "{width}x{height} content rectangle"
            );
            if max_row + 1 < size {
                assert!(!inputs.valid[(max_row + 1) * size], "{width}x{height} row");
            }
            if max_col + 1 < size {
                assert!(!inputs.valid[max_col + 1], "{width}x{height} col");
            }
        }
    }

    #[test]
    fn large_downscale_reuses_every_vertical_tap_row() {
        use std::collections::BTreeSet;
        use std::sync::Mutex;

        // ~10x downscale: each output row taps far more than the old fixed
        // four-row cache, so a small cache would recompute source rows.
        let (width, height, nw, nh) = (1200usize, 4000usize, 128usize, 256usize);
        let rgb = pseudo_random_rgb(width, height, 0x207);
        let ty = axis_taps(height, nh);
        let needed: BTreeSet<usize> = ty.iter().flatten().map(|&(sy, _)| sy).collect();
        assert!(
            ty.iter().map(Vec::len).max().unwrap() > 4,
            "the shape must exercise more taps than the old fixed cache"
        );

        let calls = Mutex::new(Vec::<usize>::new());
        let out = resize_area_streaming(&rgb, width, height, nw, nh, 1, |sy| {
            calls.lock().unwrap().push(sy);
        })
        .unwrap();
        let calls = calls.into_inner().unwrap();
        assert_eq!(
            calls.len(),
            needed.len(),
            "with one worker each needed source row is computed exactly once"
        );
        assert_eq!(
            out,
            resize_area_rgb_full_horiz_reference(&rgb, width, height, nw, nh, 4)
        );
    }
}
