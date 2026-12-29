//! Progressive scale expansion with the upstream detector's FIFO rules
//! (`orono-ocr-web/src/pse.mjs`; see NOTICE for attribution).

use crate::error::OronoError;

use super::contour::{approximate_contour, contour_for_label, Point};

/// A connected text region recovered by PSE.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PseRegion {
    pub polygon: Vec<Point>,
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
    pub score: f32,
}

fn core_labels(
    full: &[bool],
    core: &[bool],
    width: usize,
    height: usize,
    min_area: usize,
) -> (Vec<i32>, i32) {
    let n = full.len();
    // `0` is unlabelled, `-1` is a visited core pixel of a too-small (or not yet
    // committed) component, and positive values are final component labels.
    // `expand_labels` treats `-1` like `0` for expansion, so a small core
    // component can still be absorbed into a nearby region.
    let mut labels = vec![0i32; n];
    let mut queue: Vec<usize> = Vec::new();
    let mut count = 0i32;
    let is_seed = |p: usize| core[p] && full[p];
    let bottom = width.saturating_mul(height.saturating_sub(1));
    for i in 0..n {
        if labels[i] != 0 || !is_seed(i) {
            continue;
        }
        labels[i] = -1;
        queue.clear();
        queue.push(i);
        let mut head = 0;
        while head < queue.len() {
            let p = queue[head];
            head += 1;
            let column = p % width;
            let mut visit = |q: usize, queue: &mut Vec<usize>| {
                if labels[q] == 0 && is_seed(q) {
                    labels[q] = -1;
                    queue.push(q);
                }
            };
            if p >= width {
                visit(p - width, &mut queue);
            }
            if p < bottom {
                visit(p + width, &mut queue);
            }
            if column > 0 {
                visit(p - 1, &mut queue);
            }
            if column + 1 < width {
                visit(p + 1, &mut queue);
            }
        }
        if queue.len() >= min_area {
            count += 1;
            for &j in &queue {
                labels[j] = count;
            }
        }
    }
    (labels, count)
}

/// Grows core labels into the full mask; ties resolve by FIFO order (up, down, left, right).
pub(crate) fn expand_labels(
    full: &[bool],
    core: &[bool],
    width: usize,
    height: usize,
    min_area: usize,
) -> (Vec<i32>, i32) {
    let (mut labels, count) = core_labels(full, core, width, height, min_area);
    let mut last_x = -1i64;
    let mut last_y = -1i64;
    let mut queue: Vec<usize> = Vec::new();
    for p in 0..full.len() {
        if full[p] {
            last_x = last_x.max((p % width) as i64);
            last_y = (p / width) as i64;
        }
        if labels[p] > 0 {
            queue.push(p);
        }
    }
    let mut head = 0;
    while head < queue.len() {
        let p = queue[head];
        head += 1;
        let x = (p % width) as i64;
        let label = labels[p];
        if p >= width && labels[p - width] <= 0 && full[p - width] {
            labels[p - width] = label;
            queue.push(p - width);
        }
        if (p as i64) < last_y * width as i64 && labels[p + width] <= 0 && full[p + width] {
            labels[p + width] = label;
            queue.push(p + width);
        }
        if x > 0 && labels[p - 1] <= 0 && full[p - 1] {
            labels[p - 1] = label;
            queue.push(p - 1);
        }
        if x < last_x && labels[p + 1] <= 0 && full[p + 1] {
            labels[p + 1] = label;
            queue.push(p + 1);
        }
    }
    (labels, count)
}

fn trace_regions(
    labels: &[i32],
    count: i32,
    logits: &[f32],
    width: usize,
    height: usize,
    score_threshold: f32,
) -> Vec<PseRegion> {
    let slots = count as usize + 1;
    let mut sizes = vec![0usize; slots];
    let mut first = vec![0usize; slots];
    let mut score_sums = vec![0f64; slots];
    for (p, &id) in labels.iter().enumerate() {
        if id <= 0 {
            continue;
        }
        let id = id as usize;
        if sizes[id] == 0 {
            first[id] = p;
        }
        sizes[id] += 1;
        score_sums[id] += f64::from(sigmoid(logits[p]));
    }
    let mut out = Vec::new();
    for id in 1..=count {
        let slot = id as usize;
        let score = (score_sums[slot] / sizes[slot] as f64) as f32;
        if score < score_threshold {
            continue;
        }
        let points = contour_for_label(labels, width, height, id, first[slot]);
        if points.len() < 3 {
            continue;
        }
        let polygon = approximate_contour(&points);
        if polygon.len() < 3 {
            continue;
        }
        let x0 = polygon.iter().map(|p| p[0]).min().unwrap_or(0);
        let y0 = polygon.iter().map(|p| p[1]).min().unwrap_or(0);
        let x1 = polygon.iter().map(|p| p[0]).max().unwrap_or(0);
        let y1 = polygon.iter().map(|p| p[1]).max().unwrap_or(0);
        if (x1 - x0).min(y1 - y0) < 2 {
            continue;
        }
        out.push(PseRegion {
            polygon,
            x0,
            y0,
            x1,
            y1,
            score,
        });
    }
    out
}

/// Runs PSE on a `[2, height, width]` flattened `text_logits` map (channel 0 = full, 1 = core).
pub(crate) fn expand_detector_logits(
    logits: &[f32],
    valid: &[bool],
    width: usize,
    height: usize,
    score_threshold: f32,
    min_area: usize,
) -> Result<Vec<PseRegion>, OronoError> {
    const CHANNELS: usize = 2;
    let size = width.checked_mul(height).ok_or_else(|| {
        OronoError::Inference(format!("detector map size overflows: {width}x{height}"))
    })?;
    let values = size.checked_mul(CHANNELS).ok_or_else(|| {
        OronoError::Inference(format!(
            "detector map size overflows: {width}x{height}x{CHANNELS}"
        ))
    })?;
    if logits.len() != values {
        return Err(OronoError::Inference(format!(
            "unexpected koume text_logits length: expected {values}, got {}",
            logits.len()
        )));
    }
    if valid.len() != size {
        return Err(OronoError::Inference(format!(
            "unexpected detector valid-mask length: expected {size}, got {}",
            valid.len()
        )));
    }
    let mut full = vec![false; size];
    let mut core = vec![false; size];
    for i in 0..size {
        // NaN logits fail `> 0.0` and are treated as background.
        if !valid[i] || logits[i].partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
            continue;
        }
        full[i] = true;
        core[i] = logits[i + size] > 0.0;
    }
    let (labels, count) = expand_labels(&full, &core, width, height, min_area);
    Ok(trace_regions(
        &labels,
        count,
        logits,
        width,
        height,
        score_threshold,
    ))
}

/// Sigmoid of one detector logit.
///
/// Computed on demand for the regions that survive, instead of materializing a
/// full-page probability array that is only read for labelled pixels.
fn sigmoid(logit: f32) -> f32 {
    let e = (-f64::from(logit)).exp() as f32;
    1.0 / (1.0 + e)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand_pse(full: &[f32], core: &[f32], w: usize, h: usize) -> Vec<PseRegion> {
        let f: Vec<bool> = full.iter().map(|v| *v > 0.5).collect();
        let c: Vec<bool> = core.iter().map(|v| *v > 0.5).collect();
        let (labels, count) = expand_labels(&f, &c, w, h, 8);
        // The production path reads logits; the fixtures state probabilities.
        let logits: Vec<f32> = full
            .iter()
            .map(|&p| {
                if p <= 0.0 {
                    f32::NEG_INFINITY
                } else {
                    (p / (1.0 - p)).ln()
                }
            })
            .collect();
        trace_regions(&labels, count, &logits, w, h, 0.85)
    }

    #[test]
    fn separates_two_adjacent_vertical_line_cores() {
        let (w, h) = (20usize, 20usize);
        let mut full = vec![0f32; w * h];
        let mut core = vec![0f32; w * h];
        for y in 2..18 {
            for x in 2..=4 {
                full[y * w + x] = 0.95;
            }
            core[y * w + 3] = 0.95;
            for x in 10..=12 {
                full[y * w + x] = 0.95;
            }
            core[y * w + 11] = 0.95;
        }
        let regions = expand_pse(&full, &core, w, h);
        assert_eq!(regions.len(), 2);
        for r in &regions {
            assert!(r.y1 - r.y0 > r.x1 - r.x0);
        }
    }

    #[test]
    fn rejects_undersized_core_even_when_it_could_expand() {
        let (w, h) = (24usize, 16usize);
        let mut full = vec![0f32; w * h];
        let mut core = vec![0f32; w * h];
        for y in 2..14 {
            for x in 2..6 {
                full[y * w + x] = 1.0;
            }
            for x in 17..21 {
                full[y * w + x] = 1.0;
            }
        }
        for y in 3..10 {
            core[y * w + 3] = 1.0;
        }
        for y in 3..11 {
            core[y * w + 18] = 1.0;
        }
        let regions = expand_pse(&full, &core, w, h);
        assert_eq!(regions.len(), 1);
        let r = &regions[0];
        assert_eq!([r.x0, r.y0, r.x1, r.y1], [17, 2, 20, 13]);
    }

    #[test]
    fn contested_pixels_go_to_the_earlier_fifo_seed() {
        // Two single-column cores separated by one shared full pixel column.
        let (w, h) = (7usize, 12usize);
        let mut full = vec![false; w * h];
        let mut core = vec![false; w * h];
        for y in 1..11 {
            for x in 1..=5 {
                full[y * w + x] = true;
            }
            core[y * w + 1] = true;
            core[y * w + 5] = true;
        }
        let (labels, count) = expand_labels(&full, &core, w, h, 8);
        assert_eq!(count, 2);
        // Column 3 is equidistant; the left seed is queued first and wins via the left/right order.
        assert_eq!(labels[5 * w + 2], 1);
        assert_eq!(labels[5 * w + 4], 2);
        assert_eq!(labels[5 * w + 3], 1);
    }

    #[test]
    fn undersized_core_pixels_are_still_absorbed_by_a_larger_label() {
        // A single-pixel core below `min_area` sits in the same full region as
        // a valid core. It must not be reported as its own label, and the
        // expansion must still be able to claim its pixels.
        let (w, h) = (12usize, 8usize);
        let mut full = vec![false; w * h];
        let mut core = vec![false; w * h];
        for y in 1..7 {
            for x in 1..11 {
                full[y * w + x] = true;
            }
        }
        for y in 2..6 {
            for x in 2..4 {
                core[y * w + x] = true;
            }
        }
        core[3 * w + 9] = true;
        let (labels, count) = expand_labels(&full, &core, w, h, 4);
        assert_eq!(count, 1);
        assert!(labels.iter().all(|&label| label >= 0));
        assert_eq!(
            labels[7 * w + 10],
            0,
            "outside the full mask stays unlabelled"
        );
        for y in 1..7 {
            for x in 1..11 {
                assert_eq!(labels[y * w + x], 1, "({x},{y}) must be expanded");
            }
        }
    }

    #[test]
    fn overflowing_detector_map_dimensions_are_rejected_without_panicking() {
        // `width * height` fits in `usize`, but the two-channel count overflows.
        let width = usize::MAX / 2 + 1;
        let err = expand_detector_logits(&[], &[], width, 1, 0.5, 1).unwrap_err();
        assert!(matches!(err, OronoError::Inference(_)), "{err:?}");
        let err = expand_detector_logits(&[], &[], usize::MAX, 2, 0.5, 1).unwrap_err();
        assert!(matches!(err, OronoError::Inference(_)), "{err:?}");
    }

    #[test]
    fn detector_logits_with_wrong_length_are_rejected() {
        let (w, h) = (4usize, 3usize);
        let valid = vec![true; w * h];
        let ok = vec![0.0f32; 2 * w * h];
        assert!(expand_detector_logits(&ok, &valid, w, h, 0.5, 1).is_ok());
        for len in [0, 2 * w * h - 1, 2 * w * h + 1, w * h] {
            let logits = vec![0.0f32; len];
            assert!(
                matches!(
                    expand_detector_logits(&logits, &valid, w, h, 0.5, 1),
                    Err(OronoError::Inference(_))
                ),
                "len={len}"
            );
        }
        assert!(expand_detector_logits(&ok, &valid[1..], w, h, 0.5, 1).is_err());
    }

    #[test]
    fn low_score_and_tiny_regions_are_dropped() {
        let (w, h) = (20usize, 20usize);
        let mut full = vec![0f32; w * h];
        let mut core = vec![0f32; w * h];
        for y in 2..12 {
            for x in 2..8 {
                full[y * w + x] = 0.6;
                core[y * w + x] = 0.6;
            }
        }
        assert!(expand_pse(&full, &core, w, h).is_empty());
        assert!(expand_pse(&vec![0.0; w * h], &vec![0.0; w * h], w, h).is_empty());
    }
}
