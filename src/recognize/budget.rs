//! Recognizer memory budgets and byte model.

use super::*;

/// Transient-memory budget for recognizer batches running concurrently.
///
/// This bounds packed inputs, logits and `tract`'s working set; it is not an
/// allocator limit. PBI-21 measured a 127-line page peaking at ~1.18 GiB with
/// 4-way concurrency versus ~596 MiB serially, so 256 MiB keeps large-batch
/// pages close to the serial peak while still allowing small batches to run in
/// parallel. `OronoConfig` is intentionally unchanged.
///
/// Planning also splits same-shape groups into batches small enough that up to
/// `parallelism` requests fit this budget together: a single maximum-size batch
/// would otherwise consume the whole budget and force the inflight window down
/// to one request, serializing the page.
///
/// `inflight` never drops below 1, so a single request larger than this budget
/// is still allowed to run; the budget bounds concurrency, not one request's size.
/// One request's size is bounded separately by [`RECOGNIZER_RETAINED_BUDGET_BYTES`].
pub(crate) const RECOGNIZER_INFLIGHT_BUDGET_BYTES: usize = 256 * 1024 * 1024;

/// Budget for memory that cannot be split across requests.
///
/// Bounds the sum of all rectified crops (checked before any crop is allocated)
/// and one request's packed input plus logits, counting the logits twice as
/// conservative headroom now that backends hand over owned logits. Batches are
/// shrunk to fit; inputs that cannot fit return [`OronoError::BudgetExceeded`].
/// The two checks are independent: the budget applies to the crop set and to
/// one request separately, not to their sum.
pub(crate) const RECOGNIZER_RETAINED_BUDGET_BYTES: usize = 256 * 1024 * 1024;

/// Byte model shared by recognizer planning and validation.
///
/// One place for the three size formulas. The retained budget applies to the
/// crop set and to one request independently: the two checks are not summed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MemoryModel;

impl MemoryModel {
    /// Bytes of one rectified crop with `frames` frames, or `None` on overflow.
    pub(crate) fn item_bytes(frames: usize) -> Option<usize> {
        frames
            .checked_mul(KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE)?
            .checked_mul(std::mem::size_of::<f32>())
    }

    /// Bytes held by one request of `batch` items: packed input plus logits
    /// counted twice as conservative headroom. `None` on overflow.
    pub(crate) fn request_bytes(batch: usize, frames: usize) -> Option<usize> {
        let input = Self::item_bytes(frames)?.checked_mul(batch)?;
        let logits = batch
            .checked_mul(frames)?
            .checked_mul(VOCAB_SIZE * std::mem::size_of::<f32>())?;
        input.checked_add(logits.checked_mul(2)?)
    }

    /// Approximate transient bytes for one request.
    ///
    /// Covers the packed input, the returned logits and the `tract` working
    /// set. The estimate is deliberately conservative: it bounds concurrency
    /// and sizes batch chunks to fit that concurrency; it never changes
    /// rectification or decoding. Extreme values saturate at `usize::MAX` so
    /// debug builds cannot overflow.
    pub(crate) fn estimated_request_bytes(batch: usize, frames: usize) -> usize {
        let pixels_per_item = frames
            .saturating_mul(KIBINAGO_FRAME_WIDTH)
            .saturating_mul(crate::backend::KIBINAGO_SHORT_SIDE);
        let input = batch
            .saturating_mul(pixels_per_item)
            .saturating_mul(std::mem::size_of::<f32>());
        let logits = batch
            .saturating_mul(frames)
            .saturating_mul(VOCAB_SIZE)
            .saturating_mul(std::mem::size_of::<f32>());
        input
            .saturating_add(logits)
            .saturating_mul(TRACT_WORKING_SET_MULTIPLIER)
    }
}

/// Rejects the page before any crop is allocated when the crops alone exceed `budget`.
pub(crate) fn check_crops_budget(
    frame_counts: impl Iterator<Item = usize>,
    budget: usize,
) -> Result<(), OronoError> {
    let mut total = 0usize;
    for frames in frame_counts {
        total = MemoryModel::item_bytes(frames)
            .and_then(|bytes| total.checked_add(bytes))
            .filter(|&t| t <= budget)
            .ok_or_else(|| {
                OronoError::BudgetExceeded(format!(
                    "rectified crops exceed the {budget}-byte budget; split the input into fewer lines"
                ))
            })?;
    }
    Ok(())
}

/// Largest batch of `frames`-wide items whose retained bytes fit `budget`.
pub(crate) fn max_items_within_budget(frames: usize, budget: usize) -> usize {
    match MemoryModel::request_bytes(1, frames) {
        Some(per_item) if per_item > 0 => budget / per_item,
        Some(_) => usize::MAX,
        None => 0,
    }
}

/// Largest batch of `frames`-wide items that lets `parallelism` requests run
/// together within the inflight budget estimate.
///
/// Planning caps same-shape groups by this value so a maximum-size batch does
/// not consume the whole inflight budget and serialize the page. Always at
/// least 1; extreme budgets saturate without panicking.
pub(crate) fn max_items_within_inflight(
    frames: usize,
    inflight_budget: usize,
    parallelism: usize,
) -> usize {
    let parallelism = parallelism.max(1);
    let per_request_budget = inflight_budget / parallelism;
    let per_item = MemoryModel::estimated_request_bytes(1, frames).max(1);
    (per_request_budget / per_item).max(1)
}

/// Working-set multiplier applied to input+logits bytes.
///
/// PBI-21 measured 3.6x-6.4x for 32-frame batches; use the conservative end.
pub(crate) const TRACT_WORKING_SET_MULTIPLIER: usize = 6;

/// Maximum number of polygon vertices accepted for one detected line.
///
/// The Koume detector approximates PSE contours on a 1024x1024 canvas, so real
/// outputs are far below this bound; the limit caps caller-supplied line lists
/// before polygons are cloned into filters and output lines.
pub(crate) const MAX_POLYGON_POINTS: usize = 16_384;

/// Aggregate byte cap for all input line polygons before cloning.
pub(crate) const MAX_TOTAL_POLYGON_BYTES: usize = 64 * 1024 * 1024;

/// Bytes held by one polygon with `points` vertices; `None` on overflow.
pub(crate) fn polygon_bytes(points: usize) -> Option<usize> {
    points.checked_mul(std::mem::size_of::<[f32; 2]>())
}

/// Rejects oversized line polygons before any clone or recognition work.
pub(crate) fn check_polygon_budget_with_limit(
    lines: &[DetectedLine],
    total_limit: usize,
) -> Result<(), OronoError> {
    let mut total = 0usize;
    for (index, line) in lines.iter().enumerate() {
        if line.polygon.len() > MAX_POLYGON_POINTS {
            return Err(OronoError::BudgetExceeded(format!(
                "line {index} polygon has {} points, exceeding the {MAX_POLYGON_POINTS}-point limit",
                line.polygon.len()
            )));
        }
        let bytes = polygon_bytes(line.polygon.len()).ok_or_else(|| {
            OronoError::BudgetExceeded(format!(
                "line {index} polygon size overflows the addressable budget"
            ))
        })?;
        total = total
            .checked_add(bytes)
            .filter(|&value| value <= total_limit)
            .ok_or_else(|| {
                OronoError::BudgetExceeded(format!(
                    "line polygons exceed the {total_limit}-byte budget; split the input into fewer lines"
                ))
            })?;
    }
    Ok(())
}

pub(crate) fn check_polygon_budget(lines: &[DetectedLine]) -> Result<(), OronoError> {
    check_polygon_budget_with_limit(lines, MAX_TOTAL_POLYGON_BYTES)
}

/// Caps concurrent recognizer requests to the memory budget and parallelism.
pub(crate) fn inflight_window(
    parallelism: usize,
    max_request_bytes: usize,
    budget: usize,
) -> usize {
    let parallelism = parallelism.max(1);
    if max_request_bytes == 0 {
        return parallelism;
    }
    (budget / max_request_bytes).clamp(1, parallelism)
}
