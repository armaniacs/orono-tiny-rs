//! Recognizer batching and planning.

use super::*;

/// Internal recognizer input bucket width in frames (16 pixels per frame).
///
/// Nearby line lengths share one tensor shape so the backend can batch them.
/// The original frame count is retained per line for CTC prefix decoding.
pub(crate) const FRAME_BUCKET_SIZE: usize = 8;

pub(crate) fn frame_bucket(frames: usize) -> usize {
    if frames == 0 {
        0
    } else {
        frames.div_ceil(FRAME_BUCKET_SIZE) * FRAME_BUCKET_SIZE
    }
}
/// Internal grouping strategy for recognizer batches.
///
/// Production selects [`Grouping::Exact`] when
/// [`OronoConfig::exact_frame_width`] is enabled and [`Grouping::Bucket`]
/// otherwise. [`Grouping::Exact`] keeps every line at its true frame count so
/// tests and the opt-in setting can compare bucketed and exact inference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Grouping {
    /// Round each line up to [`FRAME_BUCKET_SIZE`] frames so nearby lengths batch.
    Bucket,
    /// Keep each line's rectified frame count unchanged.
    Exact,
}

impl Grouping {
    /// Recognizer tensor width in frames for one rectified crop.
    ///
    /// This is the only place the strategies differ: padding always targets the
    /// group key, so `Exact` never pads past the crop's own frame count.
    pub(crate) fn frames(self, frames: usize) -> usize {
        match self {
            Self::Bucket => frame_bucket(frames),
            Self::Exact => frames,
        }
    }
}

/// Memory budgets injected into recognizer planning and orchestration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MemoryBudget {
    /// Approximate transient-memory budget for concurrent requests.
    pub(crate) inflight: usize,
    /// Budget for one request's retained input and logits.
    pub(crate) retained: usize,
}

impl MemoryBudget {
    /// Production budgets used by the recognition entry points.
    pub(crate) const PRODUCTION: Self = Self {
        inflight: RECOGNIZER_INFLIGHT_BUDGET_BYTES,
        retained: RECOGNIZER_RETAINED_BUDGET_BYTES,
    };
}

/// Internal execution options for the recognizer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RecognizeOptions {
    pub(crate) grouping: Grouping,
    pub(crate) budget: MemoryBudget,
}

/// One backend request planned from line indices.
///
/// `members` are indices into the input line slice, in input order. They are
/// separate from the original crop frame count, which CTC decoding keeps using.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlannedBatch {
    pub(crate) orientation: Orientation,
    /// Bucket width in frames shared by every member of this batch.
    pub(crate) frames: usize,
    pub(crate) members: Vec<usize>,
}

/// Pure output of batch planning: ordered requests plus the concurrency window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BatchPlan {
    pub(crate) batches: Vec<PlannedBatch>,
    pub(crate) inflight: usize,
}

/// Groups rectified lines into recognizer batches and computes the inflight window.
///
/// `crop_frames[index]` is the rectified frame count for line `index`, or `None`
/// when the line could not be rectified and should not be batched. This function
/// depends only on line metadata, crop frame counts, config, parallelism and
/// budgets; it performs no image access or backend calls.
pub(crate) fn plan_batches(
    lines: &[DetectedLine],
    crop_frames: &[Option<usize>],
    config: &OronoConfig,
    grouping: Grouping,
    parallelism: usize,
    budget: MemoryBudget,
) -> Result<BatchPlan, OronoError> {
    // Groups keep first-seen order so backend calls are deterministic. The
    // boolean records whether the bucket contains more than one original frame
    // length; only those groups need to stay together to realize batching.
    // `group_indices` maps each shape key to its index in `groups` so lookup is
    // O(1); iteration still walks `groups` to preserve first-seen order.
    let mut groups: Vec<((Orientation, usize), Vec<usize>, bool)> = Vec::new();
    let mut group_indices: HashMap<(Orientation, usize), usize> = HashMap::new();
    for (index, (line, frames)) in lines.iter().zip(crop_frames).enumerate() {
        if let Some(frames) = *frames {
            let key = (line.orientation, grouping.frames(frames));
            if let Some(&group_index) = group_indices.get(&key) {
                let (_, members, mixed_frames) = &mut groups[group_index];
                if let Some(&first) = members.first() {
                    let first_frames = crop_frames.get(first).copied().flatten();
                    if first_frames != Some(frames) {
                        *mixed_frames = true;
                    }
                }
                members.push(index);
            } else {
                group_indices.insert(key, groups.len());
                groups.push((key, vec![index], false));
            }
        }
    }
    let mut batches = Vec::new();
    for ((orientation, frames), members, mixed_frames) in &groups {
        // Keep small mixed-length groups in one batch: splitting them into
        // single-line calls would discard the bucketing benefit. Same-length
        // groups retain PBI-16's parallel splitting behavior.
        let small_mixed = *mixed_frames && members.len() <= parallelism;
        let parallel_chunk_size = if small_mixed {
            members.len()
        } else {
            members.len().div_ceil(parallelism).max(1)
        };
        let base_chunk_size = config
            .max_batch_size
            .min(parallel_chunk_size)
            .min(max_items_within_budget(*frames, budget.retained))
            .max(1);
        // Only split an already-serialized group so `parallelism` requests fit
        // the inflight budget together. Groups that already run concurrently
        // keep their previous batch composition and ordering behavior. When
        // even a single-line request cannot run concurrently, splitting would
        // only change batch composition without enabling parallelism.
        let serialized = inflight_window(
            parallelism,
            MemoryModel::estimated_request_bytes(base_chunk_size, *frames),
            budget.inflight,
        ) <= 1;
        let can_run_concurrently = inflight_window(
            parallelism,
            MemoryModel::estimated_request_bytes(1, *frames),
            budget.inflight,
        ) > 1;
        let chunk_size = if small_mixed || !serialized || !can_run_concurrently {
            base_chunk_size
        } else {
            base_chunk_size
                .min(max_items_within_inflight(
                    *frames,
                    budget.inflight,
                    parallelism,
                ))
                .max(1)
        };
        for chunk in members.chunks(chunk_size) {
            // Every chunk uses the group width, even a single line: measured on real
            // models, a short line run at its own exact width loses trailing
            // characters (`(5` vs `(5)`), so the text would depend on how the
            // line happened to be chunked.
            if !MemoryModel::request_bytes(chunk.len(), *frames)
                .is_some_and(|b| b <= budget.retained)
            {
                return Err(OronoError::BudgetExceeded(format!(
                    "a recognizer request of {} line(s) x {frames} frames exceeds the {}-byte budget",
                    chunk.len(),
                    budget.retained
                )));
            }
            batches.push(PlannedBatch {
                orientation: *orientation,
                frames: *frames,
                members: chunk.to_vec(),
            });
        }
    }
    let max_request_bytes = batches
        .iter()
        .map(|batch| MemoryModel::estimated_request_bytes(batch.members.len(), batch.frames))
        .max()
        .unwrap_or(0);
    let inflight = inflight_window(parallelism, max_request_bytes, budget.inflight);
    Ok(BatchPlan { batches, inflight })
}
