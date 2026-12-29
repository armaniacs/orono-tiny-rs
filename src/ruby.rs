//! Optional geometric filter for ruby (furigana) lines.
//!
//! Ruby lines are short, thin lines running parallel and adjacent to a larger
//! body line. The rule uses only line geometry, not detection scores or areas,
//! because body lines can be as small as ruby lines on dense pages.

use crate::types::{DetectedLine, Orientation};

const PARALLEL_COS_LIMIT: f32 = 0.985;
const RUBY_THICKNESS_RATIO_LIMIT: f32 = 0.65;
const RUBY_LENGTH_RATIO_LIMIT: f32 = 0.8;
const RUBY_ALONG_OVERLAP_LIMIT: f32 = 0.5;
const GAP_MIN_RATIO: f32 = -0.35;
const GAP_MAX_RATIO: f32 = 0.25;

#[derive(Debug, Clone, Copy)]
struct Geometry {
    orientation: Orientation,
    center: [f32; 2],
    axis: [f32; 2],
    normal: [f32; 2],
    thickness: f32,
    length: f32,
    along_lo: f32,
    along_hi: f32,
}

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

fn vector_length(v: [f32; 2]) -> f32 {
    (v[0] * v[0] + v[1] * v[1]).sqrt()
}

fn normalize(v: [f32; 2]) -> Option<[f32; 2]> {
    let length = vector_length(v);
    if !length.is_finite() || length <= 1e-6 {
        return None;
    }
    Some([v[0] / length, v[1] / length])
}

fn geometry(line: &DetectedLine) -> Option<Geometry> {
    let q = line.quad;
    let (axis_raw, normal_raw) = match line.orientation {
        Orientation::Vertical => (sub(q[2], q[1]), sub(q[1], q[0])),
        Orientation::Horizontal => (sub(q[1], q[0]), sub(q[2], q[1])),
    };
    let axis = normalize(axis_raw)?;
    let normal = normalize(normal_raw)?;
    let center = [
        (q[0][0] + q[1][0] + q[2][0] + q[3][0]) / 4.0,
        (q[0][1] + q[1][1] + q[2][1] + q[3][1]) / 4.0,
    ];
    if !center[0].is_finite() || !center[1].is_finite() {
        return None;
    }
    let mut along = [0f32; 4];
    let mut across = [0f32; 4];
    for (index, point) in q.iter().enumerate() {
        let offset = sub(*point, center);
        along[index] = dot(offset, axis);
        across[index] = dot(offset, normal);
    }
    if along.iter().chain(&across).any(|value| !value.is_finite()) {
        return None;
    }
    let along_lo = along.iter().copied().fold(f32::INFINITY, f32::min);
    let along_hi = along.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let across_lo = across.iter().copied().fold(f32::INFINITY, f32::min);
    let across_hi = across.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let thickness = across_hi - across_lo;
    let length = along_hi - along_lo;
    if !(thickness > 0.0 && length > 0.0) {
        return None;
    }
    Some(Geometry {
        orientation: line.orientation,
        center,
        axis,
        normal,
        thickness,
        length,
        along_lo,
        along_hi,
    })
}

fn is_ruby_candidate(ruby: &Geometry, body: &Geometry) -> bool {
    if ruby.orientation != body.orientation {
        return false;
    }
    if dot(ruby.axis, body.axis).abs() < PARALLEL_COS_LIMIT {
        return false;
    }
    if ruby.thickness > body.thickness * RUBY_THICKNESS_RATIO_LIMIT {
        return false;
    }
    if ruby.length > body.length * RUBY_LENGTH_RATIO_LIMIT {
        return false;
    }
    let center_along = dot(sub(ruby.center, body.center), body.axis);
    let ruby_start = center_along - ruby.length / 2.0;
    let ruby_end = center_along + ruby.length / 2.0;
    let overlap = ruby_end.min(body.along_hi) - ruby_start.max(body.along_lo);
    if overlap < ruby.length * RUBY_ALONG_OVERLAP_LIMIT {
        return false;
    }
    let perpendicular = dot(sub(ruby.center, body.center), body.normal).abs();
    let gap = perpendicular - (body.thickness + ruby.thickness) / 2.0;
    gap >= GAP_MIN_RATIO * body.thickness && gap <= GAP_MAX_RATIO * body.thickness
}

/// Returns one flag per input line: `false` marks a ruby line to exclude.
///
/// The flag is computed from the input set only, so applying the filter twice
/// produces the same result as applying it once.
pub(crate) fn keep_flags(lines: &[DetectedLine]) -> Vec<bool> {
    let geometries: Vec<Option<Geometry>> = lines.iter().map(geometry).collect();
    let mut keep = vec![true; lines.len()];
    for (index, ruby) in geometries.iter().enumerate() {
        let Some(ruby) = ruby else {
            continue;
        };
        let is_ruby = geometries.iter().enumerate().any(|(other, body)| {
            other != index && body.is_some_and(|body| is_ruby_candidate(ruby, &body))
        });
        if is_ruby {
            keep[index] = false;
        }
    }
    keep
}

/// Removes ruby lines from `lines`, preserving the order of retained lines.
///
/// Detection and recognition both apply the filter through this function so
/// the same geometric rule filters the same rows on either path.
pub(crate) fn retain_non_ruby(lines: &[DetectedLine]) -> Vec<DetectedLine> {
    let keep = keep_flags(lines);
    lines
        .iter()
        .zip(keep)
        .filter_map(|(line, keep)| keep.then_some(line.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vertical(x0: f32, x1: f32, y0: f32, y1: f32) -> DetectedLine {
        let quad = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        DetectedLine {
            quad,
            polygon: quad.to_vec(),
            orientation: Orientation::Vertical,
            detection_score: 0.9,
        }
    }

    fn horizontal(x0: f32, x1: f32, y0: f32, y1: f32) -> DetectedLine {
        let quad = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        DetectedLine {
            quad,
            polygon: quad.to_vec(),
            orientation: Orientation::Horizontal,
            detection_score: 0.9,
        }
    }

    #[test]
    fn vertical_ruby_beside_body_is_excluded() {
        let body = vertical(100.0, 145.0, 100.0, 1000.0);
        let ruby = vertical(145.0, 169.0, 150.0, 250.0);
        assert_eq!(keep_flags(&[body, ruby]), vec![true, false]);
    }

    #[test]
    fn horizontal_ruby_above_body_is_excluded() {
        let body = horizontal(100.0, 700.0, 100.0, 145.0);
        let ruby = horizontal(150.0, 300.0, 76.0, 100.0);
        assert_eq!(keep_flags(&[body, ruby]), vec![true, false]);
    }

    #[test]
    fn short_line_stacked_along_the_axis_is_kept() {
        let body = vertical(100.0, 145.0, 100.0, 1000.0);
        let below = vertical(100.0, 133.0, 1010.0, 1090.0);
        assert_eq!(keep_flags(&[body, below]), vec![true, true]);
    }

    #[test]
    fn similarly_sized_neighbor_is_kept() {
        let body = vertical(100.0, 145.0, 100.0, 1000.0);
        let neighbor = vertical(145.0, 185.0, 150.0, 450.0);
        assert_eq!(keep_flags(&[body, neighbor]), vec![true, true]);
    }

    #[test]
    fn distant_thin_line_is_kept() {
        let body = vertical(100.0, 145.0, 100.0, 1000.0);
        let far = vertical(175.0, 199.0, 150.0, 250.0);
        assert_eq!(keep_flags(&[body, far]), vec![true, true]);
    }

    #[test]
    fn smaller_header_line_below_a_title_is_kept() {
        let title = horizontal(100.0, 717.0, 96.0, 148.0);
        let header = horizontal(102.0, 463.0, 172.0, 206.0);
        assert_eq!(keep_flags(&[title, header]), vec![true, true]);
    }

    #[test]
    fn degenerate_quads_are_kept_without_panicking() {
        let degenerate = DetectedLine {
            quad: [[0.0; 2]; 4],
            polygon: Vec::new(),
            orientation: Orientation::Vertical,
            detection_score: 0.0,
        };
        let body = vertical(100.0, 145.0, 100.0, 1000.0);
        assert_eq!(keep_flags(&[body, degenerate]), vec![true, true]);
    }

    #[test]
    fn flags_are_idempotent() {
        let body = vertical(100.0, 145.0, 100.0, 1000.0);
        let ruby = vertical(145.0, 169.0, 150.0, 250.0);
        let lines = vec![body, ruby];
        let keep = keep_flags(&lines);
        let remaining: Vec<DetectedLine> = lines
            .into_iter()
            .zip(&keep)
            .filter_map(|(line, keep)| keep.then_some(line))
            .collect();
        assert_eq!(keep_flags(&remaining), vec![true]);
    }

    #[test]
    fn retain_non_ruby_drops_ruby_lines_preserving_order() {
        let first = vertical(100.0, 145.0, 100.0, 1000.0);
        let ruby = vertical(145.0, 169.0, 150.0, 250.0);
        let last = horizontal(100.0, 700.0, 100.0, 145.0);
        let lines = vec![first.clone(), ruby, last.clone()];
        assert_eq!(retain_non_ruby(&lines), vec![first, last]);
    }

    #[test]
    fn retain_non_ruby_keeps_all_lines_when_none_are_ruby() {
        let body = vertical(100.0, 145.0, 100.0, 1000.0);
        let neighbor = vertical(100.0, 133.0, 1010.0, 1090.0);
        let lines = vec![body.clone(), neighbor.clone()];
        assert_eq!(retain_non_ruby(&lines), vec![body, neighbor]);
    }

    #[test]
    fn retain_non_ruby_is_idempotent() {
        let body = vertical(100.0, 145.0, 100.0, 1000.0);
        let ruby = vertical(145.0, 169.0, 150.0, 250.0);
        let lines = vec![body, ruby];
        let once = retain_non_ruby(&lines);
        assert_eq!(retain_non_ruby(&once), once);
    }
}
