//! Rotating calipers and float32 corner reconstruction following OpenCV 4.11 `minAreaRect`
//! and `RotatedRect::points` via `orono-ocr-web/src/rotated_quad.mjs` (see NOTICE).
//!
//! Intermediate values are rounded to `f32` at the same points as the upstream
//! implementation so that vertex order and half-pixel results stay comparable.

use std::f64::consts::PI;

type P = [f32; 2];

fn mul(a: f32, b: f32) -> f32 {
    a * b
}

fn edge(a: P, b: P) -> P {
    [b[0] - a[0], b[1] - a[1]]
}

fn dot(a: P, b: P) -> f32 {
    (f64::from(a[0]) * f64::from(b[0]) + f64::from(mul(a[1], b[1]))) as f32
}

fn difference_of_products(a: f32, b: f32, c: f32, d: f32) -> f32 {
    (f64::from(a) * f64::from(b) - f64::from(mul(c, d))) as f32
}

fn norm(v: P) -> f32 {
    (v[0] * v[0] + v[1] * v[1]).sqrt()
}

fn cross(a: P, b: P) -> f64 {
    f64::from(a[0]) * f64::from(b[1]) - f64::from(a[1]) * f64::from(b[0])
}

fn hull(points: &[P]) -> Vec<P> {
    let mut indices: Vec<usize> = (0..points.len()).collect();
    indices.sort_by(|&a, &b| {
        points[a][0]
            .total_cmp(&points[b][0])
            .then(points[a][1].total_cmp(&points[b][1]))
            .then(a.cmp(&b))
    });
    let side = |order: &[usize]| {
        let mut boundary: Vec<usize> = Vec::new();
        for &i in order {
            while boundary.len() >= 2 {
                let a = points[boundary[boundary.len() - 2]];
                let b = points[boundary[boundary.len() - 1]];
                if cross(edge(a, b), edge(a, points[i])) > 0.0 {
                    break;
                }
                boundary.pop();
            }
            boundary.push(i);
        }
        boundary.pop();
        boundary
    };
    let ascending = side(&indices);
    indices.reverse();
    let descending = side(&indices);
    if ascending.len() + descending.len() < 3 {
        return vec![points[indices[0]], points[indices[indices.len() - 1]]];
    }
    let order: Vec<usize> = descending.into_iter().chain(ascending).collect();

    // cv::convexHull rotates a contour-ordered hull if its indices can be made monotone.
    let len = order.len();
    let mut increasing = 0;
    let mut first = 0;
    let mut last = 0;
    for i in 0..len {
        if order[i] < order[(i + 1) % len] {
            increasing += 1;
        }
        if order[i] < order[first] {
            first = i;
        }
        if order[i] > order[last] {
            last = i;
        }
    }
    let start = if increasing == len - 1 {
        first
    } else if increasing == 1 {
        last
    } else {
        0
    };
    order[start..]
        .iter()
        .chain(order[..start].iter())
        .map(|&i| points[i])
        .collect()
}

fn rotate_for_side(v: P, side: usize) -> P {
    let [x, y] = v;
    match side {
        1 => [y, -x],
        2 => [-x, -y],
        3 => [-y, x],
        _ => [x, y],
    }
}

struct Frame {
    center: P,
    w: f32,
    h: f32,
    angle: f64,
}

struct Candidate {
    horizontal: P,
    vertical: P,
    width: f32,
    height: f32,
    area: f32,
    left: P,
    bottom: P,
}

fn min_area_frame(points: &[P]) -> Frame {
    let n = points.len();
    let vectors: Vec<P> = (0..n)
        .map(|i| edge(points[i], points[(i + 1) % n]))
        .collect();
    let inverse_lengths: Vec<f32> = vectors
        .iter()
        .map(|v| {
            (1.0 / (f64::from(v[0]) * f64::from(v[0]) + f64::from(v[1]) * f64::from(v[1])).sqrt())
                as f32
        })
        .collect();
    let mut sides = [0usize; 4];
    for i in 1..n {
        let [x, y] = points[i];
        if y < points[sides[0]][1] {
            sides[0] = i;
        }
        if x > points[sides[1]][0] {
            sides[1] = i;
        }
        if y > points[sides[2]][1] {
            sides[2] = i;
        }
        if x < points[sides[3]][0] {
            sides[3] = i;
        }
    }
    let mut best: Option<Candidate> = None;
    for _ in 0..n {
        let rotated: Vec<P> = sides
            .iter()
            .enumerate()
            .map(|(side, &i)| rotate_for_side(vectors[i], side))
            .collect();
        let mut side = 0;
        for i in 1..4 {
            if dot(rotate_for_side(rotated[i], 1), rotated[side]) < 0.0 {
                side = i;
            }
        }
        let i = sides[side];
        let horizontal = [
            mul(rotated[side][0], inverse_lengths[i]),
            mul(rotated[side][1], inverse_lengths[i]),
        ];
        let vertical = [-horizontal[1], horizontal[0]];
        sides[side] = (i + 1) % n;
        let width = dot(edge(points[sides[3]], points[sides[1]]), horizontal);
        let height = dot(edge(points[sides[0]], points[sides[2]]), vertical);
        let area = mul(width, height);
        if best.as_ref().is_none_or(|b| area <= b.area) {
            best = Some(Candidate {
                horizontal,
                vertical,
                width,
                height,
                area,
                left: points[sides[3]],
                bottom: points[sides[0]],
            });
        }
    }
    let best = best.expect("hull has at least three points");
    let [a, b] = best.horizontal;
    let [c, d] = best.vertical;
    let p = dot([a, b], best.left);
    let q = dot([c, d], best.bottom);
    let inverse = 1.0 / difference_of_products(a, d, c, b);
    let cx = mul(difference_of_products(p, d, q, b), inverse);
    let cy = mul(difference_of_products(a, q, c, p), inverse);
    let u = [mul(a, best.width), mul(b, best.width)];
    let v = [mul(c, best.height), mul(d, best.height)];
    let center = [cx + mul(u[0] + v[0], 0.5), cy + mul(u[1] + v[1], 0.5)];
    let w = (f64::from(u[0]).powi(2) + f64::from(u[1]).powi(2)).sqrt() as f32;
    let h = (f64::from(v[0]).powi(2) + f64::from(v[1]).powi(2)).sqrt() as f32;
    let radians = f64::from(u[1]).atan2(f64::from(u[0])) as f32;
    let degrees = (f64::from(mul(radians, 180.0)) / PI) as f32;
    let angle = f64::from(degrees) * PI / 180.0;
    Frame {
        center,
        w,
        h,
        angle,
    }
}

fn box_points(frame: &Frame) -> [P; 4] {
    let [x, y] = frame.center;
    let (w, h) = (f64::from(frame.w), f64::from(frame.h));
    let a = mul(frame.angle.sin() as f32, 0.5);
    let b = mul(frame.angle.cos() as f32, 0.5);
    let (a64, b64) = (f64::from(a), f64::from(b));
    let (x64, y64) = (f64::from(x), f64::from(y));
    let p = [
        ((x64 - a64 * h) as f32 as f64 - b64 * w) as f32,
        ((y64 + b64 * h) as f32 as f64 - a64 * w) as f32,
    ];
    let q = [
        ((x64 + a64 * h) as f32 as f64 - b64 * w) as f32,
        ((y64 - b64 * h) as f32 as f64 - a64 * w) as f32,
    ];
    [
        p,
        q,
        [2.0 * x - p[0], 2.0 * y - p[1]],
        [2.0 * x - q[0], 2.0 * y - q[1]],
    ]
}

/// Minimum-area rotated quad on the canvas, ordered clockwise from the edge closest to `+x`.
///
/// Falls back to the axis-aligned bounding box for degenerate polygons.
pub(crate) fn canvas_quad(polygon: &[P], bbox: [f32; 4]) -> [P; 4] {
    let [x0, y0, x1, y1] = bbox;
    let fallback = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
    if polygon.is_empty() {
        return fallback;
    }
    let boundary = hull(polygon);
    if boundary.len() <= 2 {
        return fallback;
    }
    let frame = min_area_frame(&boundary);
    if frame.w.min(frame.h) <= 0.0 || !frame.w.is_finite() || !frame.h.is_finite() {
        return fallback;
    }
    let mut quad = box_points(&frame);
    let cx = quad.iter().fold(0f32, |s, p| s + p[0]) * 0.25;
    let cy = quad.iter().fold(0f32, |s, p| s + p[1]) * 0.25;
    let angle = |p: &P| f64::from(p[1] - cy).atan2(f64::from(p[0] - cx));
    quad.sort_by(|a, b| angle(a).total_cmp(&angle(b)));

    let mut start = 0;
    let mut rightness = f64::NEG_INFINITY;
    for i in 0..4 {
        let v = edge(quad[i], quad[(i + 1) % 4]);
        let score = f64::from(v[0]) / f64::from(norm(v)).max(1e-8);
        let score = f64::from(score as f32);
        if score > rightness {
            rightness = score;
            start = i;
        }
    }
    let mut out = quad;
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = quad[(start + i) % 4];
    }
    out
}

/// Maps a canvas quad into original image coordinates and decides the writing direction.
///
/// Returns `None` for quads whose original-space area is below one pixel.
pub(crate) fn page_quad(
    canvas: &[P; 4],
    scale_x: f64,
    scale_y: f64,
    width: usize,
    height: usize,
) -> Option<([P; 4], bool)> {
    let horizontal = norm(edge(canvas[0], canvas[3])) < norm(edge(canvas[0], canvas[1]));
    let quad = map_points(canvas, scale_x, scale_y, width, height);
    let mut double_area = 0f64;
    for i in 0..4 {
        double_area += cross(quad[i], quad[(i + 1) % 4]);
    }
    if double_area.abs() < 2.0 {
        return None;
    }
    Some((quad, horizontal))
}

/// Inverse letterbox mapping with clipping to `[0, width-1] x [0, height-1]`.
pub(crate) fn map_points<const N: usize>(
    points: &[P; N],
    scale_x: f64,
    scale_y: f64,
    width: usize,
    height: usize,
) -> [P; N] {
    let inv_x = (1.0 / f64::from(scale_x as f32)) as f32;
    let inv_y = (1.0 / f64::from(scale_y as f32)) as f32;
    let max_x = width.saturating_sub(1) as f64;
    let max_y = height.saturating_sub(1) as f64;
    points.map(|[x, y]| {
        [
            f64::from(f64::from(x * inv_x).clamp(0.0, max_x) as f32),
            f64::from(f64::from(y * inv_y).clamp(0.0, max_y) as f32),
        ]
        .map(|v| v as f32)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: &[P], b: &[[f32; 2]], tol: f32) {
        assert_eq!(a.len(), b.len());
        for (p, q) in a.iter().zip(b) {
            assert!(
                (p[0] - q[0]).abs() <= tol && (p[1] - q[1]).abs() <= tol,
                "{a:?} vs {b:?}"
            );
        }
    }

    #[test]
    fn axis_aligned_rectangle_starts_at_top_left_going_clockwise() {
        let polygon = [[887.0, 89.0], [887.0, 655.0], [874.0, 655.0], [875.0, 88.0]];
        let quad = canvas_quad(&polygon, [874.0, 88.0, 887.0, 655.0]);
        approx(
            &quad,
            &[[874.0, 88.0], [887.0, 88.0], [887.0, 655.0], [874.0, 655.0]],
            1e-3,
        );
    }

    #[test]
    fn slightly_rotated_contour_keeps_float32_degree_rounding() {
        let polygon = [
            [216.0, 600.0],
            [212.0, 602.0],
            [203.0, 600.0],
            [202.0, 897.0],
            [203.0, 960.0],
            [205.0, 961.0],
            [216.0, 960.0],
            [217.0, 958.0],
        ];
        let quad = canvas_quad(&polygon, [202.0, 600.0, 217.0, 961.0]);
        approx(
            &quad,
            &[
                [201.170_41, 600.005_07],
                [215.999_91, 599.963_7],
                [217.008_33, 960.966_5],
                [202.178_83, 961.007_9],
            ],
            2e-2,
        );
    }

    #[test]
    fn degenerate_polygons_fall_back_to_the_bounding_box() {
        let collinear = [[0.0, 0.0], [5.0, 5.0], [10.0, 10.0]];
        let quad = canvas_quad(&collinear, [0.0, 0.0, 10.0, 10.0]);
        assert_eq!(quad, [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]);
        let two = [[1.0, 1.0], [4.0, 4.0]];
        assert_eq!(
            canvas_quad(&two, [1.0, 1.0, 4.0, 4.0]),
            [[1.0, 1.0], [4.0, 1.0], [4.0, 4.0], [1.0, 4.0]]
        );
        let empty: [[f32; 2]; 0] = [];
        assert_eq!(
            canvas_quad(&empty, [1.0, 2.0, 3.0, 4.0]),
            [[1.0, 2.0], [3.0, 2.0], [3.0, 4.0], [1.0, 4.0]]
        );
    }

    #[test]
    fn writing_direction_follows_edge_lengths() {
        let tall = [[10.0, 10.0], [20.0, 10.0], [20.0, 110.0], [10.0, 110.0]];
        let (_, horizontal) = page_quad(&tall, 1.0, 1.0, 200, 200).unwrap();
        assert!(!horizontal);
        let wide = [[10.0, 10.0], [110.0, 10.0], [110.0, 20.0], [10.0, 20.0]];
        let (_, horizontal) = page_quad(&wide, 1.0, 1.0, 200, 200).unwrap();
        assert!(horizontal);
    }

    #[test]
    fn inverse_mapping_clips_into_the_image_and_rejects_zero_area() {
        let quad = [[0.0, 0.0], [2000.0, 0.0], [2000.0, 2000.0], [0.0, 2000.0]];
        let (mapped, _) = page_quad(&quad, 0.5, 0.5, 100, 80).unwrap();
        for p in mapped {
            assert!((0.0..=99.0).contains(&p[0]) && (0.0..=79.0).contains(&p[1]));
        }
        let flat = [[5.0, 5.0], [6.0, 5.0], [7.0, 5.0], [8.0, 5.0]];
        assert!(page_quad(&flat, 1.0, 1.0, 100, 100).is_none());
    }
}
