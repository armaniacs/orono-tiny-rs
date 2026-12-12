//! Koume detector input: 1024px letterbox, ImageNet normalization and validity mask.
//!
//! Numeric conventions follow `orono-ocr-web/src/letterbox.mjs` (see NOTICE for the
//! upstream and OpenCV attributions): Python `round` (half to even) for the resized
//! geometry, `cv2.INTER_AREA` resampling, white padding applied *before* normalization,
//! and a nearest-neighbour affine-warp style validity mask.

use crate::error::OronoError;
use crate::parallel::{default_worker_count, for_each_chunk_mut};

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
) -> Result<Vec<u8>, OronoError> {
    let mut out = vec![0u8; nw * nh * 3];
    let stride = nw * 3;
    let inv = (1.0 / (sx * sy) as f64) as f32 as f64;
    let rows_per_chunk = nh.div_ceil(default_worker_count()).max(1);
    for_each_chunk_mut(&mut out, rows_per_chunk * stride, |start, output| {
        let first_row = start / stride;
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
) -> Result<Vec<u8>, OronoError> {
    let tx = linear_area_taps(width, nw);
    let ty = linear_area_taps(height, nh);
    let mut out = vec![0u8; nw * nh * 3];
    let stride = nw * 3;
    let px = |y: usize, x: usize, c: usize| i32::from(rgb[(y * width + x) * 3 + c]);
    let rows_per_chunk = nh.div_ceil(default_worker_count()).max(1);
    for_each_chunk_mut(&mut out, rows_per_chunk * stride, |start, output| {
        let first_row = start / stride;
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

/// RGB8 resize with the 8-bit `cv2.INTER_AREA` branches.
pub(crate) fn resize_area_rgb(
    rgb: &[u8],
    width: usize,
    height: usize,
    nw: usize,
    nh: usize,
) -> Result<Vec<u8>, OronoError> {
    if nw > width || nh > height {
        return resize_linear_area(rgb, width, height, nw, nh);
    }
    if width.is_multiple_of(nw) && height.is_multiple_of(nh) {
        return resize_integer_area(rgb, width, nw, nh, width / nw, height / nh);
    }
    let tx = axis_taps(width, nw);
    let ty = axis_taps(height, nh);
    let stride = nw * 3;
    let mut horiz = vec![0f32; height * stride];
    let rows_per_chunk = height.div_ceil(default_worker_count()).max(1);
    for_each_chunk_mut(&mut horiz, rows_per_chunk * stride, |start, output| {
        let first_row = start / stride;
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
    })?;

    let mut out = vec![0u8; nh * stride];
    let output_rows_per_chunk = nh.div_ceil(default_worker_count()).max(1);
    for_each_chunk_mut(&mut out, output_rows_per_chunk * stride, |start, output| {
        let first_row = start / stride;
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
    })?;
    Ok(out)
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
    let geometry = letterbox_geometry(height, width, size);
    let (nh, nw) = (geometry.nh, geometry.nw);
    let small = resize_area_rgb(rgb, width, height, nw, nh)?;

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
    let rows_per_chunk = size.div_ceil(default_worker_count()).max(1);
    for c in 0..3 {
        let output_plane = &mut x[c * plane..(c + 1) * plane];
        let table = &tables[c];
        // If the resized nh or nw exceeds the canvas size (oversize input), the
        // excess rows/columns remain white padding. The detector input is always
        // exactly size x size.
        for_each_chunk_mut(output_plane, rows_per_chunk * size, |start, output| {
            let first_row = start / size;
            for (local_row, row) in output.chunks_mut(size).enumerate() {
                let source_row = first_row + local_row;
                for (col, value) in row.iter_mut().enumerate() {
                    *value = if source_row < nh.min(size) && col < nw.min(size) {
                        table[usize::from(small[(source_row * nw + col) * 3 + c])]
                    } else {
                        table[255]
                    };
                }
            }
        })?;
    }

    // warpAffine INTER_NEAREST rounds the inverse coordinate at 10-bit precision.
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
    for_each_chunk_mut(&mut valid, rows_per_chunk * size, |start, output| {
        let first_row = start / size;
        for (local_row, row) in output.chunks_mut(size).enumerate() {
            let y = first_row + local_row;
            if y < valid_height {
                row[..valid_width].fill(true);
            }
        }
    })?;
    Ok(DetectorInputs { x, valid, geometry })
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let out = resize_area_rgb(&rgb, w, h, nw, nh).unwrap();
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
}
