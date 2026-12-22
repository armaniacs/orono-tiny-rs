//! Kibinago line recognition: rectification, bucketed batching and CTC decoding.

mod ctc;
mod rectify;

use std::collections::HashMap;

use image::DynamicImage;

use crate::backend::{
    InferenceBackend, RecognizerBatch, RecognizerOutput, KIBINAGO_FRAME_WIDTH, VOCAB_SIZE,
};
use crate::config::OronoConfig;
use crate::error::OronoError;
use crate::page::{PageDims, PreparedPage};
use crate::parallel::map_ordered;
use crate::types::{DetectedLine, Orientation, TextLine};
use crate::vocab::Vocab;

/// Internal recognizer input bucket width in frames (16 pixels per frame).
///
/// Nearby line lengths share one tensor shape so the backend can batch them.
/// The original frame count is retained per line for CTC prefix decoding.
const FRAME_BUCKET_SIZE: usize = 8;

fn frame_bucket(frames: usize) -> usize {
    if frames == 0 {
        0
    } else {
        frames.div_ceil(FRAME_BUCKET_SIZE) * FRAME_BUCKET_SIZE
    }
}

/// Transient-memory budget for recognizer batches running concurrently.
///
/// This bounds packed inputs, logits and `tract`'s working set; it is not an
/// allocator limit. PBI-21 measured a 127-line page peaking at ~1.18 GiB with
/// 4-way concurrency versus ~596 MiB serially, so 256 MiB keeps large-batch
/// pages close to the serial peak while still allowing small batches to run in
/// parallel. `OronoConfig` is intentionally unchanged.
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
struct MemoryModel;

impl MemoryModel {
    /// Bytes of one rectified crop with `frames` frames, or `None` on overflow.
    fn item_bytes(frames: usize) -> Option<usize> {
        frames
            .checked_mul(KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE)?
            .checked_mul(std::mem::size_of::<f32>())
    }

    /// Bytes held by one request of `batch` items: packed input plus logits
    /// counted twice as conservative headroom. `None` on overflow.
    fn request_bytes(batch: usize, frames: usize) -> Option<usize> {
        let input = Self::item_bytes(frames)?.checked_mul(batch)?;
        let logits = batch
            .checked_mul(frames)?
            .checked_mul(VOCAB_SIZE * std::mem::size_of::<f32>())?;
        input.checked_add(logits.checked_mul(2)?)
    }

    /// Approximate transient bytes for one request.
    ///
    /// Covers the packed input, the returned logits and the `tract` working
    /// set. The estimate is deliberately conservative: it is used only to bound
    /// concurrency, never to change batching or outputs. Extreme values
    /// saturate at `usize::MAX` so debug builds cannot overflow.
    fn estimated_request_bytes(batch: usize, frames: usize) -> usize {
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
fn check_crops_budget(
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
fn max_items_within_budget(frames: usize, budget: usize) -> usize {
    match MemoryModel::request_bytes(1, frames) {
        Some(per_item) if per_item > 0 => budget / per_item,
        Some(_) => usize::MAX,
        None => 0,
    }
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
fn polygon_bytes(points: usize) -> Option<usize> {
    points.checked_mul(std::mem::size_of::<[f32; 2]>())
}

/// Rejects oversized line polygons before any clone or recognition work.
fn check_polygon_budget_with_limit(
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

fn check_polygon_budget(lines: &[DetectedLine]) -> Result<(), OronoError> {
    check_polygon_budget_with_limit(lines, MAX_TOTAL_POLYGON_BYTES)
}

/// Caps concurrent recognizer requests to the memory budget and parallelism.
fn inflight_window(parallelism: usize, max_request_bytes: usize, budget: usize) -> usize {
    let parallelism = parallelism.max(1);
    if max_request_bytes == 0 {
        return parallelism;
    }
    (budget / max_request_bytes).clamp(1, parallelism)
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
    fn frames(self, frames: usize) -> usize {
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
    const PRODUCTION: Self = Self {
        inflight: RECOGNIZER_INFLIGHT_BUDGET_BYTES,
        retained: RECOGNIZER_RETAINED_BUDGET_BYTES,
    };
}

/// Internal execution options for the recognizer.
#[derive(Debug, Clone, Copy)]
struct RecognizeOptions {
    grouping: Grouping,
    budget: MemoryBudget,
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
        let parallel_chunk_size = if *mixed_frames && members.len() <= parallelism {
            members.len()
        } else {
            members.len().div_ceil(parallelism).max(1)
        };
        let chunk_size = config
            .max_batch_size
            .min(parallel_chunk_size)
            .min(max_items_within_budget(*frames, budget.retained))
            .max(1);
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

/// Validates the flat buffer length a rectified crop must have.
///
/// `rectify_line` always produces `frames * 16 * 64` values, but this function
/// is the boundary where a future invariant break must become an
/// [`OronoError`] instead of a slice panic.
fn validate_crop_len(crop: &rectify::RectifiedLine) -> Result<(), OronoError> {
    let expected = crop.frames * KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE;
    if crop.data.len() == expected {
        Ok(())
    } else {
        Err(OronoError::Inference(format!(
            "rectified crop length mismatch: expected {expected} values for {} frames, got {}",
            crop.frames,
            crop.data.len()
        )))
    }
}

/// Appends one rectified crop to a batch buffer, padding the long axis with
/// white (`0.0`) up to `bucket_frames`.
///
/// Returns [`OronoError::Inference`] if the crop buffer does not match its
/// declared frame count; no partial tensor is appended in that case.
fn append_padded_crop(
    packed: &mut Vec<f32>,
    crop: &rectify::RectifiedLine,
    orientation: Orientation,
    bucket_frames: usize,
) -> Result<(), OronoError> {
    validate_crop_len(crop)?;
    if bucket_frames < crop.frames {
        return Err(OronoError::Inference(format!(
            "bucket frames {bucket_frames} cannot hold a crop with {} frames",
            crop.frames
        )));
    }
    match orientation {
        Orientation::Vertical => {
            packed.extend_from_slice(&crop.data);
            let padding = (bucket_frames - crop.frames)
                * KIBINAGO_FRAME_WIDTH
                * crate::backend::KIBINAGO_SHORT_SIDE;
            packed.resize(packed.len() + padding, 0.0);
        }
        Orientation::Horizontal => {
            let source_width = crop.frames * KIBINAGO_FRAME_WIDTH;
            let target_width = bucket_frames * KIBINAGO_FRAME_WIDTH;
            for row in 0..crate::backend::KIBINAGO_SHORT_SIDE {
                let start = row * source_width;
                packed.extend_from_slice(&crop.data[start..start + source_width]);
                packed.resize(packed.len() + (target_width - source_width), 0.0);
            }
        }
    }
    Ok(())
}

/// Recognizes `lines` and returns one [`TextLine`] per input line, in input order.
///
/// Lines sharing `(orientation, frame bucket)` are batched up to `config.max_batch_size`.
/// Lines that cannot be rectified are returned with empty text and confidence `0.0`.
#[cfg(test)]
pub(crate) fn recognize_lines(
    backend: &dyn InferenceBackend,
    vocab: &Vocab,
    image: &DynamicImage,
    lines: &[DetectedLine],
    config: &OronoConfig,
) -> Result<Vec<TextLine>, OronoError> {
    let grouping = if config.exact_frame_width {
        Grouping::Exact
    } else {
        Grouping::Bucket
    };
    recognize_lines_with(backend, vocab, image, lines, config, grouping)
}

/// Implementation of [`recognize_lines`] with an explicit grouping strategy.
///
/// `grouping` only changes the batching key (and therefore the padded tensor
/// width); rectification, decoding and the returned line order are identical.
#[cfg(test)]
pub(crate) fn recognize_lines_with(
    backend: &dyn InferenceBackend,
    vocab: &Vocab,
    image: &DynamicImage,
    lines: &[DetectedLine],
    config: &OronoConfig,
    grouping: Grouping,
) -> Result<Vec<TextLine>, OronoError> {
    recognize_lines_with_budget(
        backend,
        vocab,
        image,
        lines,
        config,
        RecognizeOptions {
            grouping,
            budget: MemoryBudget::PRODUCTION,
        },
    )
}

/// Validates line geometry and the crop budget before any crop is allocated.
fn validate_lines(
    width: usize,
    height: usize,
    lines: &[DetectedLine],
    retained_budget: usize,
) -> Result<(), OronoError> {
    let geometries = line_geometries(width, height, lines);
    validate_lines_with_geometry(width, height, lines, &geometries, retained_budget)
}

/// Computes each line's crop geometry once; empty for zero-sized pages.
fn line_geometries(
    width: usize,
    height: usize,
    lines: &[DetectedLine],
) -> Vec<Option<rectify::CropGeometry>> {
    if width == 0 || height == 0 {
        return vec![None; lines.len()];
    }
    lines
        .iter()
        .map(|line| rectify::crop_geometry(&line.quad, line.orientation))
        .collect()
}

/// Validates lines against already computed geometries and the crop budget.
fn validate_lines_with_geometry(
    width: usize,
    height: usize,
    lines: &[DetectedLine],
    geometries: &[Option<rectify::CropGeometry>],
    retained_budget: usize,
) -> Result<(), OronoError> {
    if width == 0 || height == 0 {
        return check_polygon_budget(lines);
    }
    for (index, (line, geometry)) in lines.iter().zip(geometries).enumerate() {
        let non_finite = line.quad.iter().flatten().any(|value| !value.is_finite());
        if non_finite || geometry.is_some_and(|geometry| geometry.is_singular()) {
            return Err(OronoError::Inference(format!(
                "line {index} ({:?}) has a degenerate quad {:?}",
                line.orientation, line.quad
            )));
        }
    }
    check_polygon_budget(lines)?;
    check_crops_budget(
        geometries
            .iter()
            .filter_map(|geometry| geometry.map(|geometry| geometry.frames)),
        retained_budget,
    )
}

/// Packs crops into backend requests for one inflight window of planned batches.
fn pack_requests(
    batches: &[PlannedBatch],
    crops: &[Option<rectify::RectifiedLine>],
) -> Result<Vec<RecognizerBatch>, OronoError> {
    batches
        .iter()
        .map(|batch| {
            let per_item =
                batch.frames * KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE;
            let mut packed = Vec::with_capacity(batch.members.len() * per_item);
            for &index in &batch.members {
                if let Some(crop) = &crops[index] {
                    append_padded_crop(&mut packed, crop, batch.orientation, batch.frames)?;
                }
            }
            Ok(RecognizerBatch {
                orientation: batch.orientation,
                batch: batch.members.len(),
                frames: batch.frames,
                input: packed,
            })
        })
        .collect()
}

/// Validates one backend output for `batch` and decodes it into per-line results.
fn decode_batch_output(
    output: Result<RecognizerOutput, OronoError>,
    batch: &PlannedBatch,
    lines: &[DetectedLine],
    crop_frames: &[Option<usize>],
    vocab: &Vocab,
    parallelism: usize,
    results: &mut [(String, f32)],
) -> Result<(), OronoError> {
    let members = &batch.members;
    let RecognizerOutput { steps, logits } = output?;
    // The request as a whole produced no time steps, so no line can be
    // named; per-line context starts below, where slots map to `lines`.
    if steps == 0 {
        return Err(OronoError::UnexpectedOutputShape {
            expected: "at least one output time step".to_string(),
            actual: "0 steps".to_string(),
        });
    }
    let expected = members
        .len()
        .checked_mul(steps)
        .and_then(|value| value.checked_mul(VOCAB_SIZE))
        .ok_or_else(|| OronoError::UnexpectedOutputShape {
            expected: format!("[{}][{steps}][{VOCAB_SIZE}] (overflow)", members.len()),
            actual: format!("{} values", logits.len()),
        })?;
    if logits.len() != expected {
        return Err(OronoError::UnexpectedOutputShape {
            expected: format!(
                "[{}, {steps}, {VOCAB_SIZE}] ({expected} values)",
                members.len()
            ),
            actual: format!("{} values", logits.len()),
        });
    }
    let decode_jobs: Vec<(usize, usize)> = members
        .iter()
        .enumerate()
        .map(|(slot, &index)| (slot, index))
        .collect();
    let decoded = map_ordered(&decode_jobs, parallelism, |(slot, index)| {
        let row = &logits[slot * steps * VOCAB_SIZE..(slot + 1) * steps * VOCAB_SIZE];
        // Unrectified lines are never batched, so a batched index has a frame
        // count; `unwrap_or(0)` keeps the pre-existing defensive default.
        let original_frames = crop_frames[*index].unwrap_or(0);
        // Bucket padding makes `steps` larger than `original_frames`; fewer
        // steps than the line has frames would silently drop its tail.
        if steps < original_frames {
            return Err(OronoError::UnexpectedOutputShape {
                expected: format!(
                    "line {index} ({:?}, quad {:?}): at least {original_frames} steps",
                    lines[*index].orientation, lines[*index].quad
                ),
                actual: format!("{steps} steps"),
            });
        }
        // `index` is the position in the caller's `lines`, not in the bucketed batch.
        let decoded =
            ctc::greedy_decode(row, original_frames, VOCAB_SIZE, vocab).map_err(|e| match e {
                OronoError::Inference(msg) => OronoError::Inference(format!(
                    "line {index} ({:?}, quad {:?}): {msg}",
                    lines[*index].orientation, lines[*index].quad
                )),
                other => other,
            })?;
        Ok((*index, decoded))
    });
    for decoded_line in decoded {
        let (index, decoded_line) = decoded_line?;
        results[index] = decoded_line;
    }
    Ok(())
}

/// Lines prepared for the recognizer after validation and ruby filtering.
enum PreparedLines<'a> {
    Borrowed(&'a [DetectedLine]),
    Filtered(Vec<DetectedLine>),
}

impl PreparedLines<'_> {
    fn as_slice(&self) -> &[DetectedLine] {
        match self {
            Self::Borrowed(lines) => lines,
            Self::Filtered(lines) => lines,
        }
    }
}

/// Validated page and line list ready for the recognizer core.
pub(crate) struct PreparedRecognition<'a> {
    pub(crate) page: PreparedPage<'a>,
    lines: PreparedLines<'a>,
}

impl PreparedRecognition<'_> {
    pub(crate) fn lines(&self) -> &[DetectedLine] {
        self.lines.as_slice()
    }
}

/// Validates the line list and ruby filter, then prepares the RGB8 page.
///
/// The size limits were already checked when `dims` was constructed, so
/// `InputTooLarge` still wins over `BudgetExceeded` at the caller's boundary.
/// Ruby filtering happens before the full-page RGB8 conversion, and all-ruby
/// pages return `None` without preparing the page buffer.
fn prepare_recognition<'a>(
    image: &'a DynamicImage,
    lines: &'a [DetectedLine],
    config: &OronoConfig,
    retained_budget: usize,
    dims: PageDims,
) -> Result<Option<PreparedRecognition<'a>>, OronoError> {
    if lines.is_empty() {
        return Ok(None);
    }
    let (width, height) = (dims.width, dims.height);
    validate_lines(width, height, lines, retained_budget)?;
    let filtered_lines = if config.exclude_ruby_lines {
        let filtered = crate::ruby::retain_non_ruby(lines);
        if filtered.is_empty() {
            return Ok(None);
        }
        PreparedLines::Filtered(filtered)
    } else {
        PreparedLines::Borrowed(lines)
    };
    let page = PreparedPage::from_dynamic(image, dims)?;
    Ok(Some(PreparedRecognition {
        page,
        lines: filtered_lines,
    }))
}

/// Prepares detected lines and the page after the caller's vocabulary check.
pub(crate) fn prepare_detected_input<'a>(
    image: &'a DynamicImage,
    lines: &'a [DetectedLine],
    config: &OronoConfig,
    dims: PageDims,
) -> Result<Option<PreparedRecognition<'a>>, OronoError> {
    prepare_recognition(
        image,
        lines,
        config,
        MemoryBudget::PRODUCTION.retained,
        dims,
    )
}

/// Recognizes lines from a validated page prepared once for the page APIs.
pub(crate) fn recognize_lines_on_page(
    backend: &dyn InferenceBackend,
    vocab: &Vocab,
    page: &PreparedPage<'_>,
    lines: &[DetectedLine],
    config: &OronoConfig,
) -> Result<Vec<TextLine>, OronoError> {
    let grouping = if config.exact_frame_width {
        Grouping::Exact
    } else {
        Grouping::Bucket
    };
    recognize_lines_on_page_with_options(
        backend,
        vocab,
        page,
        lines,
        config,
        RecognizeOptions {
            grouping,
            budget: MemoryBudget::PRODUCTION,
        },
    )
}

/// Implementation of the test recognition helpers with injectable options.
///
/// Tests use a tiny budget to force a serial window and compare outputs with the
/// unbounded run; production passes [`MemoryBudget::PRODUCTION`].
#[cfg(test)]
fn recognize_lines_with_budget(
    backend: &dyn InferenceBackend,
    vocab: &Vocab,
    image: &DynamicImage,
    lines: &[DetectedLine],
    config: &OronoConfig,
    options: RecognizeOptions,
) -> Result<Vec<TextLine>, OronoError> {
    let dims = PageDims::checked(image.width(), image.height())?;
    let Some(prepared) = prepare_recognition(image, lines, config, options.budget.retained, dims)?
    else {
        return Ok(Vec::new());
    };
    recognize_lines_on_page_with_options(
        backend,
        vocab,
        &prepared.page,
        prepared.lines(),
        config,
        options,
    )
}

fn recognize_lines_on_page_with_options(
    backend: &dyn InferenceBackend,
    vocab: &Vocab,
    prepared: &PreparedPage<'_>,
    lines: &[DetectedLine],
    config: &OronoConfig,
    options: RecognizeOptions,
) -> Result<Vec<TextLine>, OronoError> {
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let page = prepared.as_rgb_page();
    let (width, height) = (page.width, page.height);
    validate_lines(width, height, lines, options.budget.retained)?;

    let filtered_lines;
    let lines = if config.exclude_ruby_lines {
        filtered_lines = crate::ruby::retain_non_ruby(lines);
        &filtered_lines[..]
    } else {
        lines
    };
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let parallelism = backend.recognizer_parallelism().max(1);

    let mut results: Vec<(String, f32)> = vec![(String::new(), 0.0); lines.len()];
    // Compute each line's geometry once for the warp; validation above already
    // checked the same lines before the ruby filter could change the set.
    let geometries = line_geometries(width, height, lines);
    let jobs: Vec<(&DetectedLine, Option<rectify::CropGeometry>)> =
        lines.iter().zip(geometries).collect();
    let mut crops: Vec<Option<rectify::RectifiedLine>> =
        map_ordered(&jobs, parallelism, |(_, geometry)| {
            Ok(if width == 0 || height == 0 {
                None
            } else {
                geometry.as_ref().and_then(|geometry| {
                    rectify::rectify_line_with_geometry(page.data, width, height, geometry)
                })
            })
        })
        .into_iter()
        .collect::<Result<_, _>>()?;
    let crop_frames: Vec<Option<usize>> = crops
        .iter()
        .map(|crop| crop.as_ref().map(|crop| crop.frames))
        .collect();
    let plan = plan_batches(
        lines,
        &crop_frames,
        config,
        options.grouping,
        parallelism,
        options.budget,
    )?;

    for batches in plan.batches.chunks(plan.inflight) {
        let requests = pack_requests(batches, &crops)?;
        // The packed inputs own their data, so this window's crops can go
        // before inference; decoding only needs their frame counts.
        for batch in batches {
            for &index in &batch.members {
                drop(crops[index].take());
            }
        }
        let outputs = backend.run_recognizer_batches(requests);
        if outputs.len() != batches.len() {
            return Err(OronoError::Inference(format!(
                "recognizer backend returned {} results for {} batch requests",
                outputs.len(),
                batches.len()
            )));
        }

        for (output, batch) in outputs.into_iter().zip(batches) {
            decode_batch_output(
                output,
                batch,
                lines,
                &crop_frames,
                vocab,
                parallelism,
                &mut results,
            )?;
        }
    }

    Ok(lines
        .iter()
        .zip(results)
        .map(|(line, (text, recognition_confidence))| TextLine {
            text,
            orientation: line.orientation,
            quad: line.quad,
            polygon: line.polygon.clone(),
            detection_score: line.detection_score,
            recognition_confidence,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::ctc::tests::test_vocab;
    use super::*;
    use crate::backend::DetectorLogits;
    use crate::OronoOcr;

    type Calls = std::sync::Arc<std::sync::Mutex<Vec<(Orientation, usize, usize, usize)>>>;
    type Snapshot = Vec<(String, u32, Orientation)>;

    #[derive(Default)]
    struct RecordingBackend {
        calls: Calls,
        batch_sizes: Option<std::sync::Arc<std::sync::Mutex<Vec<usize>>>>,
        inputs: Option<std::sync::Arc<std::sync::Mutex<Vec<Vec<f32>>>>>,
        wrong_length: bool,
        blank_only: bool,
        fail: bool,
        nonfinite: bool,
        nan_at: Option<(usize, usize)>,
        parallelism: usize,
        mark_each_step: bool,
        steps_override: Option<usize>,
        extra_steps: usize,
        huge_steps: bool,
    }

    impl InferenceBackend for RecordingBackend {
        fn recognizer_parallelism(&self) -> usize {
            self.parallelism.max(1)
        }

        fn run_detector(&self, _x: &[f32], _valid: &[bool]) -> Result<DetectorLogits, OronoError> {
            Err(OronoError::Inference("unused".to_string()))
        }

        fn run_recognizer(
            &self,
            orientation: Orientation,
            batch: usize,
            frames: usize,
            x: &[f32],
        ) -> Result<RecognizerOutput, OronoError> {
            if self.fail {
                return Err(OronoError::Inference("must not be called".to_string()));
            }
            self.calls
                .lock()
                .unwrap()
                .push((orientation, batch, frames, x.len()));
            if let Some(inputs) = &self.inputs {
                inputs.lock().unwrap().push(x.to_vec());
            }
            let steps = self.steps_override.unwrap_or(frames + self.extra_steps);
            if self.huge_steps {
                // Steps that cannot be multiplied by VOCAB_SIZE: returns no
                // logits so the production overflow check is exercised without
                // allocating a huge buffer here.
                return Ok((usize::MAX, Vec::new()).into());
            }
            let mut logits = vec![-1.0f32; batch * steps * VOCAB_SIZE];
            for item in 0..batch {
                for t in 0..steps {
                    let base = (item * steps + t) * VOCAB_SIZE;
                    logits[base] = 5.0;
                    if !self.blank_only && (self.mark_each_step || t == 0) {
                        let token = 1
                            + item
                            + t
                            + if orientation == Orientation::Vertical {
                                100
                            } else {
                                0
                            };
                        logits[base + token] = 10.0;
                    }
                }
            }
            if self.nonfinite {
                logits[3] = f32::NAN;
            }
            if let Some((slot, step)) = self.nan_at {
                if slot < batch {
                    logits[(slot * steps + step) * VOCAB_SIZE + 2] = f32::NAN;
                }
            }
            if self.wrong_length {
                logits.pop();
            }
            Ok((steps, logits).into())
        }

        fn run_recognizer_batches(
            &self,
            batches: Vec<RecognizerBatch>,
        ) -> Vec<Result<RecognizerOutput, OronoError>> {
            if let Some(sizes) = &self.batch_sizes {
                sizes.lock().unwrap().push(batches.len());
            }
            batches
                .into_iter()
                .map(|request| {
                    self.run_recognizer(
                        request.orientation,
                        request.batch,
                        request.frames,
                        &request.input,
                    )
                })
                .collect()
        }
    }

    /// Fake backend whose token depends on the line content, not its slot in the
    /// batch. The per-item sum ignores zero padding, so decoded text and
    /// confidence are stable across bucket widths and batch compositions.
    #[derive(Default)]
    struct ContentAddressedBackend {
        parallelism: usize,
        calls: Calls,
    }

    impl InferenceBackend for ContentAddressedBackend {
        fn recognizer_parallelism(&self) -> usize {
            self.parallelism.max(1)
        }

        fn run_detector(&self, _x: &[f32], _valid: &[bool]) -> Result<DetectorLogits, OronoError> {
            Err(OronoError::Inference("unused".to_string()))
        }

        fn run_recognizer(
            &self,
            orientation: Orientation,
            batch: usize,
            frames: usize,
            x: &[f32],
        ) -> Result<RecognizerOutput, OronoError> {
            self.calls
                .lock()
                .unwrap()
                .push((orientation, batch, frames, x.len()));
            let item_len = frames * KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE;
            let steps = frames;
            let mut logits = vec![-1.0f32; batch * steps * VOCAB_SIZE];
            for item in 0..batch {
                let start = item * item_len;
                let sum: f32 = x[start..start + item_len].iter().sum();
                let token = 1 + (sum.to_bits() as usize % (VOCAB_SIZE - 1));
                for t in 0..steps {
                    let base = (item * steps + t) * VOCAB_SIZE;
                    logits[base] = 5.0;
                    if t == 0 {
                        logits[base + token] = 10.0;
                    }
                }
            }
            Ok((steps, logits).into())
        }
    }

    fn content_backend(parallelism: usize) -> (ContentAddressedBackend, Calls) {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        (
            ContentAddressedBackend {
                parallelism,
                calls: calls.clone(),
            },
            calls,
        )
    }

    fn line(quad: [[f32; 2]; 4], orientation: Orientation) -> DetectedLine {
        DetectedLine {
            quad,
            polygon: quad.to_vec(),
            orientation,
            detection_score: 0.9,
        }
    }

    fn horizontal(y: f32) -> DetectedLine {
        horizontal_width(y, 120.0)
    }

    fn horizontal_width(y: f32, width: f32) -> DetectedLine {
        line(
            [
                [10.0, y],
                [10.0 + width, y],
                [10.0 + width, y + 20.0],
                [10.0, y + 20.0],
            ],
            Orientation::Horizontal,
        )
    }

    fn vertical(x: f32) -> DetectedLine {
        line(
            [[x, 10.0], [x + 20.0, 10.0], [x + 20.0, 130.0], [x, 130.0]],
            Orientation::Vertical,
        )
    }

    fn engine(backend: RecordingBackend, max_batch_size: usize) -> OronoOcr {
        let config = OronoConfig {
            max_batch_size,
            ..OronoConfig::default()
        };
        OronoOcr::from_backend(Box::new(backend), config)
            .unwrap()
            .with_vocab(test_vocab())
    }

    fn page() -> DynamicImage {
        DynamicImage::new_rgb8(300, 300)
    }

    fn colored_page() -> DynamicImage {
        let rgb = image::RgbImage::from_fn(300, 300, |x, y| {
            image::Rgb([
                ((x * 7 + y * 3) % 256) as u8,
                ((x * 5 + y * 11 + 17) % 256) as u8,
                ((x * 13 + y * 2 + 37) % 256) as u8,
            ])
        });
        DynamicImage::ImageRgb8(rgb)
    }

    #[test]
    fn recognize_detected_on_colored_rgb_page_matches_full_page_gray_reference() {
        let image = colored_page();
        let rgb = image.to_rgb8();
        let lines = [
            horizontal_width(30.0, 121.0),
            vertical(150.0),
            horizontal_width(200.0, 135.0),
        ];
        let inputs = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let backend = RecordingBackend {
            inputs: Some(inputs.clone()),
            ..RecordingBackend::default()
        };
        let mut ocr = OronoOcr::from_backend(Box::new(backend), OronoConfig::default())
            .unwrap()
            .with_vocab(test_vocab());
        let out = ocr.recognize_detected(&image, &lines).unwrap();
        assert_eq!(out.len(), lines.len());
        for (line, recognized) in lines.iter().zip(&out) {
            assert_eq!(recognized.quad, line.quad);
            assert_eq!(recognized.orientation, line.orientation);
            assert!(!recognized.text.is_empty());
            assert!((0.0..=1.0).contains(&recognized.recognition_confidence));
        }

        // The backend must receive the exact tensor the old full-page gray path
        // produced, proving the production path rectifies RGB crops directly and
        // matches the reference bit for bit.
        let captured = inputs.lock().unwrap();
        assert_eq!(captured.len(), 2, "one horizontal and one vertical request");
        let expected_batches: &[(Orientation, usize, &[usize])] = &[
            (Orientation::Horizontal, 32, &[0, 2]),
            (Orientation::Vertical, 24, &[1]),
        ];
        for (captured_request, &(orientation, frames, expected_lines)) in
            captured.iter().zip(expected_batches)
        {
            let mut expected = Vec::new();
            for &index in expected_lines {
                let line = &lines[index];
                let crop = rectify::reference::rectify_line(
                    rgb.as_raw(),
                    rgb.width() as usize,
                    rgb.height() as usize,
                    &line.quad,
                    line.orientation,
                )
                .unwrap();
                append_padded_crop(&mut expected, &crop, orientation, frames).unwrap();
            }
            assert_eq!(
                captured_request.len(),
                expected.len(),
                "{orientation:?} request length"
            );
            for (i, (actual, expected)) in captured_request.iter().zip(&expected).enumerate() {
                assert_eq!(
                    actual.to_bits(),
                    expected.to_bits(),
                    "{orientation:?} value {i}"
                );
            }
        }
    }

    #[test]
    fn prepared_page_rejects_mismatched_buffer_length_before_recognition() {
        let err = PreparedPage::from_rgb8(vec![0u8; 10], 4, 4).unwrap_err();
        assert!(matches!(err, OronoError::Inference(_)), "{err:?}");
    }

    #[test]
    fn exclude_ruby_lines_drops_ruby_before_recognition() {
        let lines = [
            line(
                [[100.0, 10.0], [140.0, 10.0], [140.0, 290.0], [100.0, 290.0]],
                Orientation::Vertical,
            ),
            line(
                [[140.0, 20.0], [160.0, 20.0], [160.0, 80.0], [140.0, 80.0]],
                Orientation::Vertical,
            ),
        ];
        let mut default_ocr = engine(RecordingBackend::default(), 32);
        assert_eq!(
            default_ocr
                .recognize_detected(&page(), &lines)
                .unwrap()
                .len(),
            2
        );

        let config = OronoConfig::default().with_exclude_ruby_lines(true);
        let mut ocr = OronoOcr::from_backend(Box::new(RecordingBackend::default()), config)
            .unwrap()
            .with_vocab(test_vocab());
        let out = ocr.recognize_detected(&page(), &lines).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].quad, lines[0].quad);
    }

    #[test]
    fn mixed_lines_are_batched_per_orientation_and_returned_in_input_order() {
        let mut ocr = engine(RecordingBackend::default(), 32);
        let lines = [
            horizontal(150.0),
            vertical(200.0),
            horizontal(200.0),
            vertical(240.0),
        ];
        let out = ocr.recognize_detected(&page(), &lines).unwrap();
        let texts: Vec<&str> = out.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["<1>", "<101>", "<2>", "<102>"]);
        for (text_line, detected) in out.iter().zip(&lines) {
            assert_eq!(text_line.orientation, detected.orientation);
            assert_eq!(text_line.quad, detected.quad);
            assert!((0.0..=1.0).contains(&text_line.recognition_confidence));
            // 1 / (1 + e^-5 + 8706 * e^-11) ~= 0.87 for the scripted logits.
            assert!((text_line.recognition_confidence - 0.87).abs() < 0.01);
        }
    }

    #[test]
    fn parallel_backend_splits_large_groups_and_keeps_original_line_order() {
        let backend = RecordingBackend {
            parallelism: 2,
            ..RecordingBackend::default()
        };
        let recorded = backend.calls.clone();
        let mut ocr = OronoOcr::from_backend(Box::new(backend), OronoConfig::default())
            .unwrap()
            .with_vocab(test_vocab());
        let lines = [
            horizontal(100.0),
            vertical(150.0),
            horizontal(150.0),
            vertical(200.0),
            horizontal(200.0),
            vertical(250.0),
            horizontal(250.0),
            vertical(300.0),
        ];

        let out = ocr.recognize_detected(&page(), &lines).unwrap();
        let texts: Vec<&str> = out.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(
            texts,
            ["<1>", "<101>", "<2>", "<102>", "<1>", "<101>", "<2>", "<102>"]
        );
        assert!(out
            .iter()
            .zip(lines)
            .all(|(recognized, detected)| recognized.quad == detected.quad));

        let calls = recorded.lock().unwrap();
        assert_eq!(calls.len(), 4, "each four-line group should split in two");
        assert_eq!(
            calls
                .iter()
                .map(|call| (call.0, call.1))
                .collect::<Vec<_>>(),
            vec![
                (Orientation::Horizontal, 2),
                (Orientation::Horizontal, 2),
                (Orientation::Vertical, 2),
                (Orientation::Vertical, 2),
            ]
        );
    }

    struct PanicBackend;

    impl InferenceBackend for PanicBackend {
        fn recognizer_parallelism(&self) -> usize {
            2
        }

        fn run_detector(&self, _x: &[f32], _valid: &[bool]) -> Result<DetectorLogits, OronoError> {
            Err(OronoError::Inference("unused".to_string()))
        }

        fn run_recognizer(
            &self,
            _orientation: Orientation,
            _batch: usize,
            _frames: usize,
            _x: &[f32],
        ) -> Result<RecognizerOutput, OronoError> {
            panic!("simulated recognizer panic");
        }
    }

    #[test]
    fn recognizer_panic_becomes_an_error_without_crashing_the_process() {
        let mut ocr = OronoOcr::from_backend(Box::new(PanicBackend), OronoConfig::default())
            .unwrap()
            .with_vocab(test_vocab());

        let error = ocr
            .recognize_detected(
                &page(),
                &[
                    horizontal(100.0),
                    horizontal(125.0),
                    horizontal(150.0),
                    horizontal(175.0),
                ],
            )
            .unwrap_err();
        assert!(matches!(
            error,
            OronoError::Inference(ref message) if message == "parallel worker panicked: simulated recognizer panic"
        ));
    }

    #[test]
    fn frame_bucket_rounds_up_to_eight_frame_boundaries() {
        for (frames, expected) in [
            (0, 0),
            (1, 8),
            (8, 8),
            (9, 16),
            (16, 16),
            (17, 24),
            (25, 32),
        ] {
            assert_eq!(frame_bucket(frames), expected, "frames={frames}");
        }
    }

    #[test]
    fn inconsistent_crop_length_is_an_error_not_a_panic() {
        let expected = 2 * KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE;
        for len in [expected - 1, expected + 1] {
            let crop = rectify::RectifiedLine {
                frames: 2,
                data: vec![1.0; len],
            };
            for orientation in [Orientation::Vertical, Orientation::Horizontal] {
                let mut packed = Vec::new();
                let err = append_padded_crop(&mut packed, &crop, orientation, 2)
                    .expect_err("length mismatch must be rejected");
                assert!(
                    matches!(err, OronoError::Inference(_)),
                    "{orientation:?}: {err:?}"
                );
                assert!(
                    packed.is_empty(),
                    "{orientation:?}: a partial tensor must not escape"
                );
            }
        }
    }

    #[test]
    fn bucket_narrower_than_crop_is_rejected() {
        let crop = rectify::RectifiedLine {
            frames: 40,
            data: vec![0.0; 40 * KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE],
        };
        let mut packed = Vec::new();
        let err = append_padded_crop(&mut packed, &crop, Orientation::Horizontal, 32)
            .expect_err("a bucket narrower than the crop must be rejected");
        assert!(matches!(err, OronoError::Inference(_)), "{err:?}");
        assert!(packed.is_empty());
    }

    #[test]
    fn bucket_padding_appends_white_along_each_orientations_long_axis() {
        let crop = rectify::RectifiedLine {
            frames: 2,
            data: (1..=(2 * KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE))
                .map(|value| value as f32)
                .collect(),
        };

        let mut vertical = Vec::new();
        append_padded_crop(&mut vertical, &crop, Orientation::Vertical, 4).unwrap();
        assert_eq!(
            vertical.len(),
            4 * KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE
        );
        assert_eq!(&vertical[..crop.data.len()], &crop.data[..]);
        assert!(vertical[crop.data.len()..]
            .iter()
            .all(|value| *value == 0.0));

        let mut horizontal = Vec::new();
        append_padded_crop(&mut horizontal, &crop, Orientation::Horizontal, 4).unwrap();
        assert_eq!(
            horizontal.len(),
            4 * KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE
        );
        let source_width = crop.frames * KIBINAGO_FRAME_WIDTH;
        let target_width = 4 * KIBINAGO_FRAME_WIDTH;
        for row in 0..crate::backend::KIBINAGO_SHORT_SIDE {
            let source_start = row * source_width;
            let target_start = row * target_width;
            assert_eq!(
                &horizontal[target_start..target_start + source_width],
                &crop.data[source_start..source_start + source_width]
            );
            assert!(
                horizontal[target_start + source_width..target_start + target_width]
                    .iter()
                    .all(|value| *value == 0.0)
            );
        }
    }

    #[test]
    fn varying_frame_lengths_share_a_bucket_and_keep_input_order() {
        let backend = RecordingBackend {
            parallelism: 4,
            ..RecordingBackend::default()
        };
        let recorded = backend.calls.clone();
        let mut ocr = engine(backend, 32);
        // These widths rectify to 25, 26, and 27 frames. With an 8-frame
        // bucket they must share one 32-frame recognizer request.
        let lines = [
            horizontal_width(100.0, 121.0),
            horizontal_width(150.0, 126.0),
            horizontal_width(200.0, 135.0),
        ];

        let out = ocr.recognize_detected(&page(), &lines).unwrap();
        let texts: Vec<&str> = out.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts, ["<1>", "<2>", "<3>"]);

        let calls = recorded.lock().unwrap();
        assert_eq!(calls.len(), 1, "nearby frame lengths must share one bucket");
        assert_eq!(calls[0], (Orientation::Horizontal, 3, 32, 3 * 32 * 16 * 64));
    }

    #[test]
    fn bucket_padding_cannot_emit_extra_characters() {
        let backend = RecordingBackend {
            mark_each_step: true,
            ..RecordingBackend::default()
        };
        let recorded = backend.calls.clone();
        let mut ocr = engine(backend, 32);
        let lines = [
            horizontal_width(100.0, 121.0),
            horizontal_width(150.0, 126.0),
            horizontal_width(200.0, 135.0),
        ];

        let out = ocr.recognize_detected(&page(), &lines).unwrap();
        let expected = [
            (1..=25).map(|step| format!("<{step}>")).collect::<String>(),
            (2..=27).map(|step| format!("<{step}>")).collect::<String>(),
            (3..=29).map(|step| format!("<{step}>")).collect::<String>(),
        ];
        assert_eq!(
            out.iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(recorded.lock().unwrap().len(), 1);
    }

    #[test]
    fn recognizer_receives_directional_tensor_sizes() {
        let backend = RecordingBackend::default();
        let recorded = backend.calls.clone();
        let mut ocr = OronoOcr::from_backend(Box::new(backend), OronoConfig::default())
            .unwrap()
            .with_vocab(test_vocab());
        let lines = [horizontal(150.0), vertical(200.0)];
        ocr.recognize_detected(&page(), &lines).unwrap();
        let calls = recorded.lock().unwrap().clone();
        // 120x20 crops scale by 3.2 to 384x64 (horizontal) and 64x384 (vertical): 24 frames.
        assert_eq!(
            calls,
            vec![
                (Orientation::Horizontal, 1, 24, 64 * 24 * 16),
                (Orientation::Vertical, 1, 24, 24 * 16 * 64),
            ]
        );
    }

    #[test]
    fn oversized_groups_are_split_by_max_batch_size() {
        let backend = RecordingBackend::default();
        let recorded = backend.calls.clone();
        let mut ocr = engine(backend, 1);
        let lines = [horizontal(100.0), horizontal(150.0), vertical(200.0)];
        let out = ocr.recognize_detected(&page(), &lines).unwrap();
        // Each call is a batch of one, so every line decodes as batch item 0.
        let texts: Vec<&str> = out.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["<1>", "<1>", "<101>"]);
        assert_eq!(recorded.lock().unwrap().len(), 3);
    }

    #[test]
    fn inflight_window_clamps_to_budget_and_parallelism() {
        assert_eq!(inflight_window(4, 0, 100), 4);
        assert_eq!(inflight_window(4, 25, 100), 4);
        assert_eq!(inflight_window(4, 50, 100), 2);
        assert_eq!(inflight_window(4, 100, 100), 1);
        assert_eq!(inflight_window(4, 101, 100), 1);
        assert_eq!(inflight_window(1, 10, 100), 1);
        assert_eq!(inflight_window(0, 10, 100), 1);
        assert_eq!(inflight_window(4, 10, 0), 1);
    }

    #[test]
    fn too_many_lines_are_rejected_before_any_crop_or_backend_call() {
        let lines: Vec<_> = (0..50_000).map(|_| horizontal(10.0)).collect();
        let mut ocr = engine(
            RecordingBackend {
                fail: true,
                ..RecordingBackend::default()
            },
            32,
        );
        let err = ocr.recognize_detected(&page(), &lines).unwrap_err();
        assert!(matches!(err, OronoError::BudgetExceeded(_)), "{err:?}");
    }

    #[test]
    fn typical_page_of_127_lines_is_within_the_budget() {
        let lines: Vec<_> = (0..127).map(|i| horizontal(10.0 + i as f32)).collect();
        let mut ocr = engine(RecordingBackend::default(), 32);
        assert_eq!(ocr.recognize_detected(&page(), &lines).unwrap().len(), 127);
    }

    fn tall_image() -> DynamicImage {
        DynamicImage::ImageLuma8(image::GrayImage::new(1, crate::page::MAX_INPUT_SIDE + 1))
    }

    #[test]
    fn oversized_image_is_rejected_before_rgb_conversion() {
        let backend = RecordingBackend {
            fail: true,
            ..RecordingBackend::default()
        };
        let mut ocr = engine(backend, 32);
        let err = ocr
            .recognize_detected(&tall_image(), &[horizontal(10.0)])
            .unwrap_err();
        assert!(matches!(err, OronoError::InputTooLarge { .. }), "{err:?}");
    }

    #[test]
    fn oversized_image_wins_over_the_line_budget() {
        let lines: Vec<_> = (0..50_000).map(|_| horizontal(10.0)).collect();
        let mut ocr = engine(RecordingBackend::default(), 32);
        let err = ocr.recognize_detected(&tall_image(), &lines).unwrap_err();
        assert!(matches!(err, OronoError::InputTooLarge { .. }), "{err:?}");
    }

    #[test]
    fn empty_line_list_returns_empty_for_an_oversized_image() {
        let mut ocr = engine(RecordingBackend::default(), 32);
        assert!(ocr
            .recognize_detected(&tall_image(), &[])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn zero_sized_image_keeps_the_existing_empty_text_behavior() {
        let backend = RecordingBackend {
            fail: true,
            ..RecordingBackend::default()
        };
        let mut ocr = engine(backend, 32);
        let empty = DynamicImage::ImageLuma8(image::GrayImage::new(0, 0));
        let out = ocr.recognize_detected(&empty, &[horizontal(10.0)]).unwrap();
        assert_eq!(out.len(), 1);
        assert!(out[0].text.is_empty());
    }

    #[test]
    fn image_at_the_side_limit_is_accepted() {
        let wide = DynamicImage::ImageLuma8(image::GrayImage::new(crate::page::MAX_INPUT_SIDE, 2));
        let mut ocr = engine(RecordingBackend::default(), 32);
        let out = ocr.recognize_detected(&wide, &[horizontal(0.0)]).unwrap();
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn crops_budget_boundary_and_overflow() {
        let one = MemoryModel::item_bytes(24).unwrap();
        assert!(check_crops_budget([24, 24].into_iter(), 2 * one).is_ok());
        assert!(check_crops_budget([24, 24].into_iter(), 2 * one - 1).is_err());
        assert!(check_crops_budget([usize::MAX].into_iter(), usize::MAX).is_err());
        assert!(check_crops_budget(std::iter::empty(), 0).is_ok());
        assert!(MemoryModel::request_bytes(usize::MAX, 2).is_none());
        assert!(MemoryModel::request_bytes(2, usize::MAX).is_none());
        assert_eq!(max_items_within_budget(usize::MAX, usize::MAX), 0);
    }

    #[test]
    fn retained_bytes_count_logits_twice() {
        let (batch, frames) = (3, 5);
        let input = batch * frames * KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE * 4;
        let logits = batch * frames * VOCAB_SIZE * 4;
        assert_eq!(
            MemoryModel::request_bytes(batch, frames),
            Some(input + 2 * logits)
        );
    }

    fn budget_options(
        grouping: Grouping,
        inflight_budget: usize,
        retained_budget: usize,
    ) -> RecognizeOptions {
        RecognizeOptions {
            grouping,
            budget: MemoryBudget {
                inflight: inflight_budget,
                retained: retained_budget,
            },
        }
    }

    #[test]
    fn request_budget_shrinks_batches_without_changing_output_or_rejects_single_lines() {
        let vocab = test_vocab();
        let image = page();
        let lines: Vec<_> = (0..4).map(|i| horizontal(10.0 + i as f32 * 25.0)).collect();
        let config = OronoConfig {
            max_batch_size: 32,
            ..OronoConfig::default()
        };
        let run = |budget: usize| {
            let calls = Calls::default();
            let backend = RecordingBackend {
                calls: calls.clone(),
                ..RecordingBackend::default()
            };
            let out = recognize_lines_with_budget(
                &backend,
                &vocab,
                &image,
                &lines,
                &config,
                budget_options(Grouping::Bucket, usize::MAX, budget),
            );
            let sizes: Vec<usize> = calls.lock().unwrap().iter().map(|c| c.1).collect();
            (out, sizes)
        };
        let frames = 24;
        let per_item = MemoryModel::request_bytes(1, frames).unwrap();
        let (unbounded, unbounded_sizes) = run(usize::MAX);
        let (tight, tight_sizes) = run(per_item);
        assert!(unbounded_sizes.iter().any(|&n| n > 1));
        assert!(tight_sizes.iter().all(|&n| n == 1), "{tight_sizes:?}");
        // RecordingBackend tokens depend on the batch slot, so only the shape is comparable.
        let (unbounded, tight) = (unbounded.unwrap(), tight.unwrap());
        assert_eq!(unbounded.len(), tight.len());
        assert!(tight.iter().all(|t| !t.text.is_empty()));
        let (rejected, sizes) = run(per_item - 1);
        assert!(matches!(
            rejected.unwrap_err(),
            OronoError::BudgetExceeded(_)
        ));
        assert!(sizes.is_empty(), "backend must not run: {sizes:?}");
    }

    #[test]
    fn estimated_request_bytes_counts_input_logits_and_working_set() {
        let one = MemoryModel::estimated_request_bytes(1, 1);
        let expected = (KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE + VOCAB_SIZE)
            * std::mem::size_of::<f32>()
            * TRACT_WORKING_SET_MULTIPLIER;
        assert_eq!(one, expected);
        assert_eq!(MemoryModel::estimated_request_bytes(2, 1), 2 * one);
        assert_eq!(MemoryModel::estimated_request_bytes(1, 2), 2 * one);
    }

    #[test]
    fn estimated_request_bytes_saturates_on_extreme_inputs_without_panicking() {
        assert_eq!(
            MemoryModel::estimated_request_bytes(usize::MAX, usize::MAX),
            usize::MAX
        );
        assert_eq!(
            MemoryModel::estimated_request_bytes(usize::MAX, 1),
            usize::MAX
        );
        assert_eq!(
            MemoryModel::estimated_request_bytes(1, usize::MAX),
            usize::MAX
        );
        assert_eq!(
            inflight_window(
                4,
                MemoryModel::estimated_request_bytes(usize::MAX, usize::MAX),
                RECOGNIZER_INFLIGHT_BUDGET_BYTES
            ),
            1
        );
    }

    #[test]
    fn polygon_budget_limits_per_line_and_total_with_checked_bytes() {
        let line = horizontal(10.0);
        assert_eq!(line.polygon.len(), 4);
        assert!(check_polygon_budget_with_limit(std::slice::from_ref(&line), 32).is_ok());
        assert!(matches!(
            check_polygon_budget_with_limit(std::slice::from_ref(&line), 31),
            Err(OronoError::BudgetExceeded(_))
        ));
        assert!(check_polygon_budget_with_limit(&[line.clone(), line.clone()], 64).is_ok());
        assert!(matches!(
            check_polygon_budget_with_limit(&[line.clone(), line.clone()], 63),
            Err(OronoError::BudgetExceeded(_))
        ));

        let mut at_cap = line.clone();
        at_cap.polygon = vec![[0.0f32, 0.0]; MAX_POLYGON_POINTS];
        assert!(check_polygon_budget(&[at_cap]).is_ok());

        let mut oversized = line;
        oversized.polygon = vec![[0.0f32, 0.0]; MAX_POLYGON_POINTS + 1];
        let err = check_polygon_budget(&[oversized]).unwrap_err();
        assert!(
            matches!(&err, OronoError::BudgetExceeded(message)
                if message.contains("points") && message.contains("limit")),
            "{err:?}"
        );
    }

    #[test]
    fn oversized_line_polygon_is_rejected_before_recognition_and_ruby_filter() {
        for config in [
            OronoConfig::default(),
            OronoConfig::default().with_exclude_ruby_lines(true),
        ] {
            let mut ocr = OronoOcr::from_backend(
                Box::new(RecordingBackend {
                    fail: true,
                    ..RecordingBackend::default()
                }),
                config,
            )
            .expect("valid config must construct")
            .with_vocab(test_vocab());
            let mut line = horizontal(150.0);
            line.polygon = vec![[0.0f32, 0.0]; MAX_POLYGON_POINTS + 1];
            let err = ocr.recognize_detected(&page(), &[line]).unwrap_err();
            assert!(matches!(err, OronoError::BudgetExceeded(_)), "{err:?}");
        }
    }

    #[test]
    fn oversized_polygon_is_rejected_even_for_zero_sized_image() {
        let mut ocr = engine(RecordingBackend::default(), 32);
        let empty = DynamicImage::ImageLuma8(image::GrayImage::new(0, 0));
        let mut line = horizontal(10.0);
        line.polygon = vec![[0.0f32, 0.0]; MAX_POLYGON_POINTS + 1];
        let err = ocr.recognize_detected(&empty, &[line]).unwrap_err();
        assert!(matches!(err, OronoError::BudgetExceeded(_)), "{err:?}");
    }

    #[test]
    fn production_budget_serializes_large_batches_but_keeps_small_ones_parallel() {
        let large = MemoryModel::estimated_request_bytes(32, 32);
        let small = MemoryModel::estimated_request_bytes(8, 32);
        assert_eq!(
            inflight_window(4, large, RECOGNIZER_INFLIGHT_BUDGET_BYTES),
            1
        );
        assert_eq!(
            inflight_window(4, small, RECOGNIZER_INFLIGHT_BUDGET_BYTES),
            4
        );
    }

    #[test]
    fn inflight_budget_bounds_requests_without_changing_output() {
        let vocab = test_vocab();
        let image = page();
        let lines: Vec<_> = (0..8).map(|i| horizontal(10.0 + i as f32 * 25.0)).collect();
        let config = OronoConfig {
            max_batch_size: 32,
            ..OronoConfig::default()
        };

        let run = |budget: usize| {
            let sizes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let backend = RecordingBackend {
                parallelism: 4,
                batch_sizes: Some(sizes.clone()),
                ..RecordingBackend::default()
            };
            let out = recognize_lines_with_budget(
                &backend,
                &vocab,
                &image,
                &lines,
                &config,
                budget_options(Grouping::Bucket, budget, usize::MAX),
            )
            .unwrap();
            let calls = sizes.lock().unwrap().clone();
            (out, calls)
        };

        let (unbounded, unbounded_calls) = run(usize::MAX);
        let (bounded, bounded_calls) = run(1);
        assert!(
            unbounded_calls.iter().any(|&n| n > 1),
            "the unbounded run should submit more than one request per call: {unbounded_calls:?}"
        );
        assert!(
            bounded_calls.iter().all(|&n| n == 1),
            "a one-byte budget must serialize requests: {bounded_calls:?}"
        );
        assert_eq!(unbounded.len(), bounded.len());
        for (a, b) in unbounded.iter().zip(&bounded) {
            assert_eq!(a.text, b.text);
            assert_eq!(
                a.recognition_confidence.to_bits(),
                b.recognition_confidence.to_bits()
            );
        }
    }

    #[test]
    fn output_is_invariant_to_parallelism_and_max_batch_size() {
        let vocab = test_vocab();
        let image = page();
        let lines = [
            horizontal_width(20.0, 121.0),
            horizontal_width(50.0, 200.0),
            horizontal_width(80.0, 121.0),
            vertical(30.0),
            vertical(80.0),
            vertical(130.0),
            horizontal_width(110.0, 200.0),
            horizontal_width(140.0, 121.0),
        ];
        let mut baseline: Option<Snapshot> = None;

        for parallelism in [1, 2, 4] {
            for max_batch_size in [1, 32] {
                let (backend, calls) = content_backend(parallelism);
                let config = OronoConfig {
                    max_batch_size,
                    ..OronoConfig::default()
                };
                let out = recognize_lines_with(
                    &backend,
                    &vocab,
                    &image,
                    &lines,
                    &config,
                    Grouping::Bucket,
                )
                .unwrap();
                let snapshot: Snapshot = out
                    .iter()
                    .map(|line| {
                        (
                            line.text.clone(),
                            line.recognition_confidence.to_bits(),
                            line.orientation,
                        )
                    })
                    .collect();

                for (_, batch, frames, _) in calls.lock().unwrap().iter() {
                    assert!(
                        frames.is_multiple_of(FRAME_BUCKET_SIZE),
                        "every request must use bucket frames (parallelism={parallelism}, \
                         max_batch_size={max_batch_size}, batch={batch}, frames={frames})"
                    );
                }

                match &baseline {
                    Some(baseline_snapshot) => {
                        assert_eq!(
                            &snapshot, baseline_snapshot,
                            "parallelism={parallelism}, max_batch_size={max_batch_size}"
                        );
                    }
                    None => baseline = Some(snapshot),
                }
            }
        }
    }

    #[test]
    fn single_line_chunks_use_the_bucket_width_without_changing_text() {
        let vocab = test_vocab();
        let image = page();
        let lines: Vec<_> = [125.0, 129.0, 133.0, 137.0, 141.0]
            .into_iter()
            .enumerate()
            .map(|(i, width)| horizontal_width(10.0 + i as f32 * 30.0, width))
            .collect();
        let config = OronoConfig {
            max_batch_size: 32,
            ..OronoConfig::default()
        };

        let run = |grouping: Grouping| {
            let (backend, calls) = content_backend(4);
            let out =
                recognize_lines_with(&backend, &vocab, &image, &lines, &config, grouping).unwrap();
            (out, calls)
        };
        let (bucket, bucket_calls) = run(Grouping::Bucket);
        let (exact, _) = run(Grouping::Exact);

        assert_eq!(bucket.len(), exact.len());
        // The content-addressed fake backend is shape-invariant, so confidence
        // bits match here. Real-model confidence can drift when the input width
        // changes (PBI-25 / eval §7, max 3.84e-2); PBI-25's 5e-2 test covers that.
        for (a, b) in bucket.iter().zip(&exact) {
            assert_eq!(a.text, b.text);
            assert_eq!(
                a.recognition_confidence.to_bits(),
                b.recognition_confidence.to_bits()
            );
        }

        // Five mixed-length lines with parallelism 4 split as (2, 2, 1). The
        // trailing single-line chunk must run at the bucket width like the others,
        // so every request shares one plan-cache key.
        let bucket_keys: std::collections::HashSet<_> = bucket_calls
            .lock()
            .unwrap()
            .iter()
            .map(|(orientation, batch, frames, _)| (*orientation, *batch, *frames))
            .collect();
        assert!(
            bucket_calls
                .lock()
                .unwrap()
                .iter()
                .any(|(_, batch, _, _)| *batch == 1),
            "the (2, 2, 1) split must contain a single-line chunk"
        );
        assert!(
            bucket_calls
                .lock()
                .unwrap()
                .iter()
                .all(|(_, _, frames, _)| *frames == 32),
            "every request must use the bucket width: {bucket_keys:?}"
        );
    }

    #[test]
    fn nonfinite_backend_output_is_an_error_instead_of_a_partial_page() {
        let backend = RecordingBackend {
            nonfinite: true,
            ..RecordingBackend::default()
        };
        let mut ocr = engine(backend, 32);
        let err = ocr
            .recognize_detected(&page(), &[horizontal(100.0)])
            .unwrap_err();
        assert!(matches!(err, OronoError::Inference(_)), "{err:?}");
        assert!(format!("{err}").contains("non-finite"), "{err}");
    }

    #[test]
    fn nonfinite_error_names_the_original_line_index_and_orientation() {
        // The vertical line sits first so the horizontal group's slot 1 is line 3, not 1.
        let lines = [
            horizontal(10.0),
            vertical(200.0),
            horizontal(60.0),
            horizontal(110.0),
        ];
        for (slot, step, expected) in [(0usize, 0usize, 0usize), (1, 5, 2), (2, 11, 3)] {
            let backend = RecordingBackend {
                nan_at: Some((slot, step)),
                ..RecordingBackend::default()
            };
            let mut ocr = engine(backend, 32);
            let err = ocr.recognize_detected(&page(), &lines).unwrap_err();
            let msg = format!("{err}");
            assert!(matches!(err, OronoError::Inference(_)), "{err:?}");
            assert!(
                msg.contains(&format!("line {expected} (Horizontal")),
                "{msg}"
            );
            assert!(msg.contains(&format!("step {step}, column 2")), "{msg}");
            assert!(msg.contains("quad"), "{msg}");
        }
    }

    #[test]
    fn nonfinite_in_a_padding_step_is_not_decoded() {
        let backend = RecordingBackend {
            nan_at: Some((0, 27)),
            extra_steps: 4,
            ..RecordingBackend::default()
        };
        let mut ocr = engine(backend, 32);
        let out = ocr
            .recognize_detected(&page(), &[horizontal(100.0)])
            .unwrap();
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn degenerate_and_nan_quads_are_rejected_with_their_line_index() {
        let mut nan = horizontal(60.0);
        nan.quad[2][0] = f32::NAN;
        let point = line([[50.0, 50.0]; 4], Orientation::Vertical);
        for (bad, index) in [(point, 1usize), (nan, 1)] {
            let backend = RecordingBackend {
                fail: true,
                ..RecordingBackend::default()
            };
            let mut ocr = engine(backend, 32);
            let err = ocr
                .recognize_detected(&page(), &[horizontal(10.0), bad])
                .unwrap_err();
            let msg = format!("{err}");
            assert!(msg.contains(&format!("line {index} (")), "{msg}");
            assert!(msg.contains("degenerate"), "{msg}");
        }
    }

    #[test]
    fn degenerate_quad_wins_over_the_line_budget() {
        // The degenerate-quad check runs before the crop budget, so a page that
        // is over budget *and* has a bad quad reports the quad (documented order).
        let backend = RecordingBackend {
            fail: true,
            ..RecordingBackend::default()
        };
        let mut ocr = engine(backend, 32);
        let mut lines: Vec<_> = (0..50_000).map(|_| horizontal(10.0)).collect();
        lines[1] = line([[50.0, 50.0]; 4], Orientation::Vertical);
        let err = ocr.recognize_detected(&page(), &lines).unwrap_err();
        assert!(matches!(err, OronoError::Inference(_)), "{err:?}");
        let msg = format!("{err}");
        assert!(msg.contains("line 1 ("), "{msg}");
    }

    #[test]
    fn all_blank_output_yields_empty_text_with_zero_confidence() {
        let backend = RecordingBackend {
            blank_only: true,
            ..RecordingBackend::default()
        };
        let mut ocr = engine(backend, 32);
        let out = ocr
            .recognize_detected(&page(), &[horizontal(150.0)])
            .unwrap();
        assert_eq!(out[0].text, "");
        assert_eq!(out[0].recognition_confidence, 0.0);
    }

    #[test]
    fn empty_input_never_calls_the_backend() {
        let backend = RecordingBackend {
            fail: true,
            ..RecordingBackend::default()
        };
        let mut ocr = engine(backend, 32);
        assert!(ocr.recognize_detected(&page(), &[]).unwrap().is_empty());
    }

    #[test]
    fn vocabulary_dimension_mismatch_is_an_unexpected_output_shape() {
        let backend = RecordingBackend {
            wrong_length: true,
            ..RecordingBackend::default()
        };
        let mut ocr = engine(backend, 32);
        let err = ocr
            .recognize_detected(&page(), &[horizontal(150.0)])
            .unwrap_err();
        assert!(matches!(err, OronoError::UnexpectedOutputShape { .. }));
    }

    #[test]
    fn zero_steps_is_an_unexpected_output_shape() {
        let backend = RecordingBackend {
            steps_override: Some(0),
            ..RecordingBackend::default()
        };
        let mut ocr = engine(backend, 32);
        let err = ocr
            .recognize_detected(&page(), &[horizontal(150.0)])
            .unwrap_err();
        assert!(matches!(err, OronoError::UnexpectedOutputShape { .. }));
    }

    #[test]
    fn overflowing_expected_logits_length_is_an_unexpected_output_shape() {
        let backend = RecordingBackend {
            huge_steps: true,
            ..RecordingBackend::default()
        };
        let mut ocr = engine(backend, 32);
        let err = ocr
            .recognize_detected(&page(), &[horizontal(150.0)])
            .unwrap_err();
        assert!(
            matches!(err, OronoError::UnexpectedOutputShape { .. }),
            "{err:?}"
        );
    }

    #[test]
    fn steps_shorter_than_original_frames_is_an_unexpected_output_shape() {
        let backend = RecordingBackend {
            steps_override: Some(1),
            ..RecordingBackend::default()
        };
        let mut ocr = engine(backend, 32);
        let err = ocr
            .recognize_detected(&page(), &[horizontal_width(150.0, 200.0)])
            .unwrap_err();
        let msg = err.to_string();
        assert!(
            matches!(err, OronoError::UnexpectedOutputShape { .. }),
            "{err:?}"
        );
        assert!(msg.contains("line 0"), "{msg}");
        assert!(msg.contains("Horizontal"), "{msg}");
        assert!(msg.contains("quad"), "{msg}");
    }

    #[test]
    fn steps_shorter_than_a_later_members_frames_names_that_line() {
        // Both lines share a bucket (32 frames) but have 25 and 27 frames;
        // 26 steps is enough for the first line and short for the second.
        let backend = RecordingBackend {
            steps_override: Some(26),
            ..RecordingBackend::default()
        };
        let mut ocr = engine(backend, 32);
        let lines = [horizontal_width(10.0, 121.0), horizontal_width(50.0, 135.0)];
        let err = ocr.recognize_detected(&page(), &lines).unwrap_err();
        let msg = err.to_string();
        assert!(
            matches!(err, OronoError::UnexpectedOutputShape { .. }),
            "{err:?}"
        );
        assert!(msg.contains("line 1"), "{msg}");
    }

    #[test]
    fn steps_larger_than_bucket_frames_are_accepted() {
        let backend = RecordingBackend {
            extra_steps: 3,
            ..RecordingBackend::default()
        };
        let mut ocr = engine(backend, 32);
        let lines = ocr
            .recognize_detected(&page(), &[horizontal(150.0)])
            .unwrap();
        assert_eq!(lines.len(), 1);
        assert!(!lines[0].text.is_empty());
    }

    #[test]
    fn unrecognizable_quads_yield_empty_lines_without_inference() {
        let backend = RecordingBackend {
            fail: true,
            ..RecordingBackend::default()
        };
        let mut ocr = engine(backend, 32);
        let hair = line(
            [[5.0, 0.0], [5.0001, 0.0], [5.0001, 250.0], [5.0, 250.0]],
            Orientation::Vertical,
        );
        let out = ocr.recognize_detected(&page(), &[hair]).unwrap();
        assert_eq!(
            (out[0].text.as_str(), out[0].recognition_confidence),
            ("", 0.0)
        );
    }

    #[test]
    fn missing_vocabulary_is_reported_when_lines_need_recognition() {
        let mut ocr = OronoOcr::from_backend(
            Box::new(RecordingBackend::default()),
            OronoConfig::default(),
        )
        .unwrap();
        let err = ocr
            .recognize_detected(&page(), &[horizontal(150.0)])
            .unwrap_err();
        assert!(matches!(err, OronoError::Inference(_)));
    }

    #[test]
    fn grouping_changes_only_the_frame_key_and_padding_target() {
        for frames in [0, 1, 8, 9, 16, 17, 25, 26, 32] {
            assert_eq!(Grouping::Bucket.frames(frames), frame_bucket(frames));
            assert_eq!(Grouping::Exact.frames(frames), frames);
        }

        // Padding targets the group key, so Exact never pads past the crop.
        let crop = rectify::RectifiedLine {
            frames: 25,
            data: vec![1.0; 25 * KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE],
        };
        for orientation in [Orientation::Vertical, Orientation::Horizontal] {
            let mut packed = Vec::new();
            append_padded_crop(
                &mut packed,
                &crop,
                orientation,
                Grouping::Exact.frames(crop.frames),
            )
            .unwrap();
            assert_eq!(packed.len(), crop.data.len(), "{orientation:?}");
            assert_eq!(packed, crop.data, "{orientation:?}");
        }
    }

    #[test]
    fn exact_grouping_keeps_each_lines_true_frame_count() {
        let vocab = test_vocab();
        let image = page();
        let config = OronoConfig::default();
        // These widths rectify to 25, 26, and 27 frames.
        let lines = [
            horizontal_width(100.0, 121.0),
            horizontal_width(150.0, 126.0),
            horizontal_width(200.0, 135.0),
        ];

        let bucket_backend = RecordingBackend {
            parallelism: 4,
            ..RecordingBackend::default()
        };
        let bucket_calls = bucket_backend.calls.clone();
        recognize_lines_with(
            &bucket_backend,
            &vocab,
            &image,
            &lines,
            &config,
            Grouping::Bucket,
        )
        .unwrap();
        let bucket_calls = bucket_calls.lock().unwrap().clone();
        assert_eq!(bucket_calls.len(), 1);
        assert_eq!(bucket_calls[0].1, 3, "bucket groups all three lines");
        assert_eq!(bucket_calls[0].2, 32, "bucket rounds up to 32 frames");

        let exact_backend = RecordingBackend {
            parallelism: 4,
            ..RecordingBackend::default()
        };
        let exact_calls = exact_backend.calls.clone();
        recognize_lines_with(
            &exact_backend,
            &vocab,
            &image,
            &lines,
            &config,
            Grouping::Exact,
        )
        .unwrap();
        let exact_calls = exact_calls.lock().unwrap().clone();
        assert_eq!(
            exact_calls
                .iter()
                .map(|call| (call.0, call.1, call.2))
                .collect::<Vec<_>>(),
            vec![
                (Orientation::Horizontal, 1, 25),
                (Orientation::Horizontal, 1, 26),
                (Orientation::Horizontal, 1, 27),
            ]
        );
    }

    #[test]
    fn exact_frame_width_config_uses_true_frame_counts_and_default_stays_bucketed() {
        let vocab = test_vocab();
        let image = page();
        let lines = [
            horizontal_width(100.0, 121.0),
            horizontal_width(150.0, 126.0),
            horizontal_width(200.0, 135.0),
        ];

        let default_backend = RecordingBackend {
            parallelism: 4,
            ..RecordingBackend::default()
        };
        let default_calls = default_backend.calls.clone();
        recognize_lines(
            &default_backend,
            &vocab,
            &image,
            &lines,
            &OronoConfig::default(),
        )
        .unwrap();
        let default_calls = default_calls.lock().unwrap().clone();
        assert_eq!(default_calls.len(), 1);
        assert_eq!(default_calls[0].1, 3);
        assert_eq!(default_calls[0].2, 32);

        let exact_backend = RecordingBackend {
            parallelism: 4,
            ..RecordingBackend::default()
        };
        let exact_calls = exact_backend.calls.clone();
        let config = OronoConfig::default().with_exact_frame_width(true);
        recognize_lines(&exact_backend, &vocab, &image, &lines, &config).unwrap();
        let exact_calls = exact_calls.lock().unwrap().clone();
        assert_eq!(
            exact_calls
                .iter()
                .map(|call| (call.0, call.1, call.2))
                .collect::<Vec<_>>(),
            vec![
                (Orientation::Horizontal, 1, 25),
                (Orientation::Horizontal, 1, 26),
                (Orientation::Horizontal, 1, 27),
            ]
        );
    }

    #[test]
    fn exact_grouping_matches_recognizing_each_line_alone() {
        let vocab = test_vocab();
        let image = page();
        let config = OronoConfig::default();
        let lines = [
            horizontal_width(100.0, 121.0),
            horizontal_width(150.0, 126.0),
            horizontal_width(200.0, 135.0),
        ];
        let backend = RecordingBackend {
            mark_each_step: true,
            ..RecordingBackend::default()
        };

        let exact =
            recognize_lines_with(&backend, &vocab, &image, &lines, &config, Grouping::Exact)
                .unwrap();
        assert_eq!(exact.len(), lines.len());
        for (index, line) in lines.iter().enumerate() {
            let alone = recognize_lines(
                &backend,
                &vocab,
                &image,
                std::slice::from_ref(line),
                &config,
            )
            .unwrap();
            assert_eq!(exact[index].text, alone[0].text, "line {index}");
            assert_eq!(exact[index].orientation, alone[0].orientation);
            assert!(
                (exact[index].recognition_confidence - alone[0].recognition_confidence).abs()
                    <= 1e-6,
                "line {index}: {} vs {}",
                exact[index].recognition_confidence,
                alone[0].recognition_confidence
            );
        }
    }

    type Shapes = Vec<(Orientation, usize, usize)>;

    /// Runs the content-addressed fake and returns each line's text with its
    /// confidence bits, plus the `(orientation, batch, frames)` of every request.
    fn recognize_content(
        lines: &[DetectedLine],
        max_batch_size: usize,
        parallelism: usize,
    ) -> (Vec<(String, u32)>, Shapes) {
        let vocab = test_vocab();
        let (backend, calls) = content_backend(parallelism);
        let config = OronoConfig {
            max_batch_size,
            ..OronoConfig::default()
        };
        let out = recognize_lines_with(&backend, &vocab, &page(), lines, &config, Grouping::Bucket)
            .unwrap();
        let texts = out
            .into_iter()
            .map(|line| (line.text, line.recognition_confidence.to_bits()))
            .collect();
        let shapes = calls
            .lock()
            .unwrap()
            .iter()
            .map(|&(orientation, batch, frames, _)| (orientation, batch, frames))
            .collect();
        (texts, shapes)
    }

    #[test]
    fn chunk_composition_keeps_text_for_full_partial_and_mixed_chunks() {
        let full = [
            horizontal_width(20.0, 121.0),
            horizontal_width(50.0, 126.0),
            horizontal_width(80.0, 135.0),
            horizontal_width(110.0, 121.0),
        ];
        let partial = [
            horizontal_width(20.0, 121.0),
            horizontal_width(50.0, 126.0),
            horizontal_width(80.0, 135.0),
        ];
        let mixed = [
            horizontal_width(20.0, 121.0),
            vertical(200.0),
            horizontal_width(50.0, 126.0),
            horizontal_width(80.0, 135.0),
            vertical(240.0),
        ];
        let cases: [(&str, &[DetectedLine], Shapes); 3] = [
            (
                "full",
                &full[..],
                vec![
                    (Orientation::Horizontal, 2, 32),
                    (Orientation::Horizontal, 2, 32),
                ],
            ),
            (
                "partial",
                &partial[..],
                vec![
                    (Orientation::Horizontal, 2, 32),
                    (Orientation::Horizontal, 1, 32),
                ],
            ),
            (
                "mixed",
                &mixed[..],
                vec![
                    (Orientation::Horizontal, 2, 32),
                    (Orientation::Horizontal, 1, 32),
                    (Orientation::Vertical, 2, 24),
                ],
            ),
        ];

        for (name, lines, expected_shapes) in cases {
            let reference: Vec<(String, u32)> = lines
                .iter()
                .map(|line| {
                    recognize_content(std::slice::from_ref(line), 1, 1)
                        .0
                        .remove(0)
                })
                .collect();

            let (_, shapes) = recognize_content(lines, 2, 1);
            assert_eq!(shapes, expected_shapes, "{name}: request shapes");

            for parallelism in [1, 2, 4] {
                for max_batch_size in [1, 2, 4, 32] {
                    let (texts, _) = recognize_content(lines, max_batch_size, parallelism);
                    assert_eq!(
                        texts, reference,
                        "{name}: parallelism={parallelism} max_batch_size={max_batch_size}"
                    );
                }
            }
        }
    }

    /// Records, rather than asserts, real-model text differences across worker
    /// counts and batch sizes: whether the model output is invariant under
    /// batching is not yet measured, so a failure here would be premature.
    #[cfg(feature = "tract")]
    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR and a fixture page"]
    fn real_model_text_is_recorded_over_workers_and_max_batch_size() {
        use crate::backend::TractBackend;
        use crate::loader::ModelBundle;

        let models = std::env::var("ORONO_MODELS_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from("orono-tiny-models"));
        assert!(
            models.exists(),
            "models dir not found: {}",
            models.display()
        );
        let page = std::env::var("ORONO_E2E_PAGE")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from("/tmp/orono-e2e/page.png"));
        if !page.exists() {
            eprintln!("skipping: fixture page not found (set ORONO_E2E_PAGE)");
            return;
        }

        let bundle = ModelBundle::from_dir(&models, true).expect("model bundle must load");
        let mut backend =
            TractBackend::from_bundle(&bundle, crate::backend::MAX_PLAN_CACHE_ENTRIES)
                .expect("tract backend must build");
        let image = image::open(&page).expect("fixture page must decode");
        let dims = PageDims::checked(image.width(), image.height()).unwrap();
        let detected = crate::detect::detect_lines(&backend, &image, &OronoConfig::default(), dims)
            .expect("detection must succeed");
        assert!(
            !detected.is_empty(),
            "fixture page must yield detected lines"
        );

        for exact_frame_width in [false, true] {
            let mut baseline: Option<Vec<String>> = None;
            let mut diffs = Vec::new();
            for workers in [1, 2, 4] {
                backend.set_recognizer_workers(Some(workers));
                for max_batch_size in [1, 4, 16] {
                    let config = OronoConfig::default()
                        .with_max_batch_size(max_batch_size)
                        .with_exact_frame_width(exact_frame_width);
                    let out = recognize_lines(&backend, &bundle.vocab, &image, &detected, &config)
                        .expect("recognition must succeed");
                    let texts: Vec<String> = out.into_iter().map(|line| line.text).collect();
                    match &baseline {
                        None => baseline = Some(texts),
                        Some(base) => {
                            assert_eq!(
                                texts.len(),
                                base.len(),
                                "line count (exact={exact_frame_width}, workers={workers}, max_batch_size={max_batch_size})"
                            );
                            for (index, (expected, actual)) in base.iter().zip(&texts).enumerate() {
                                if expected != actual {
                                    diffs.push(format!(
                                        "exact={exact_frame_width} workers={workers} \
                                         max_batch_size={max_batch_size} line={index}: \
                                         {expected:?} vs {actual:?}"
                                    ));
                                }
                            }
                        }
                    }
                }
            }
            println!(
                "{} lines on {} (exact={exact_frame_width}): {} text differences vs workers=1, max_batch_size=1",
                detected.len(),
                page.display(),
                diffs.len()
            );
            for diff in &diffs {
                println!("{diff}");
            }
        }
    }

    fn plan_for(
        lines: &[DetectedLine],
        crop_frames: &[Option<usize>],
        grouping: Grouping,
        max_batch_size: usize,
        parallelism: usize,
        budget: MemoryBudget,
    ) -> Result<BatchPlan, OronoError> {
        let config = OronoConfig {
            max_batch_size,
            ..OronoConfig::default()
        };
        plan_batches(lines, crop_frames, &config, grouping, parallelism, budget)
    }

    fn planned_shapes(plan: &BatchPlan) -> Vec<(Orientation, usize, Vec<usize>)> {
        plan.batches
            .iter()
            .map(|batch| (batch.orientation, batch.frames, batch.members.clone()))
            .collect()
    }

    const HUGE_BUDGET: MemoryBudget = MemoryBudget {
        inflight: usize::MAX,
        retained: usize::MAX,
    };

    #[test]
    fn plan_batches_groups_by_orientation_and_frame_bucket() {
        let lines = [
            horizontal(10.0),
            vertical(20.0),
            horizontal(30.0),
            vertical(40.0),
        ];
        let mixed_orientations = [Some(25), Some(24), Some(26), Some(24)];

        // First-seen group order (Horizontal then Vertical). Mixed lengths stay
        // together when the group is no larger than parallelism.
        let plan = plan_for(
            &lines,
            &mixed_orientations,
            Grouping::Bucket,
            32,
            2,
            HUGE_BUDGET,
        )
        .unwrap();
        assert_eq!(
            planned_shapes(&plan),
            vec![
                (Orientation::Horizontal, 32, vec![0, 2]),
                (Orientation::Vertical, 24, vec![1]),
                (Orientation::Vertical, 24, vec![3]),
            ]
        );

        let plan = plan_for(
            &lines,
            &mixed_orientations,
            Grouping::Bucket,
            32,
            1,
            HUGE_BUDGET,
        )
        .unwrap();
        assert_eq!(
            planned_shapes(&plan),
            vec![
                (Orientation::Horizontal, 32, vec![0, 2]),
                (Orientation::Vertical, 24, vec![1, 3]),
            ]
        );

        let plan = plan_for(
            &lines,
            &[Some(25), None, Some(26), Some(24)],
            Grouping::Bucket,
            32,
            1,
            HUGE_BUDGET,
        )
        .unwrap();
        assert_eq!(
            planned_shapes(&plan),
            vec![
                (Orientation::Horizontal, 32, vec![0, 2]),
                (Orientation::Vertical, 24, vec![3]),
            ],
            "lines without a crop must not appear in any batch"
        );
    }

    #[test]
    fn plan_batches_splits_same_length_and_mixed_length_groups_by_parallelism_and_max_batch() {
        let parallel_lines = vec![horizontal(10.0); 4];
        let same_length = [Some(25), Some(25), Some(25), Some(25)];

        let plan = plan_for(
            &parallel_lines,
            &same_length,
            Grouping::Bucket,
            32,
            2,
            HUGE_BUDGET,
        )
        .unwrap();
        assert_eq!(
            planned_shapes(&plan),
            vec![
                (Orientation::Horizontal, 32, vec![0, 1]),
                (Orientation::Horizontal, 32, vec![2, 3]),
            ]
        );

        let plan = plan_for(
            &parallel_lines,
            &same_length,
            Grouping::Bucket,
            3,
            1,
            HUGE_BUDGET,
        )
        .unwrap();
        assert_eq!(
            planned_shapes(&plan),
            vec![
                (Orientation::Horizontal, 32, vec![0, 1, 2]),
                (Orientation::Horizontal, 32, vec![3]),
            ]
        );

        let mixed_lines = vec![horizontal(10.0); 5];
        let mixed_frames = [Some(25), Some(26), Some(27), Some(28), Some(29)];

        let plan = plan_for(
            &mixed_lines,
            &mixed_frames[..4],
            Grouping::Bucket,
            32,
            4,
            HUGE_BUDGET,
        )
        .unwrap();
        assert_eq!(
            planned_shapes(&plan),
            vec![(Orientation::Horizontal, 32, vec![0, 1, 2, 3])],
            "a small mixed-length group must not be split"
        );

        let plan = plan_for(
            &mixed_lines,
            &mixed_frames,
            Grouping::Bucket,
            32,
            2,
            HUGE_BUDGET,
        )
        .unwrap();
        assert_eq!(
            planned_shapes(&plan),
            vec![
                (Orientation::Horizontal, 32, vec![0, 1, 2]),
                (Orientation::Horizontal, 32, vec![3, 4]),
            ]
        );
    }

    #[test]
    fn plan_batches_keeps_group_bucket_width_for_every_chunk_including_single_lines() {
        let lines = vec![horizontal(10.0); 5];
        let frames = [Some(25), Some(26), Some(27), Some(28), Some(29)];
        let plan = plan_for(&lines, &frames, Grouping::Bucket, 32, 4, HUGE_BUDGET).unwrap();
        assert_eq!(
            planned_shapes(&plan),
            vec![
                (Orientation::Horizontal, 32, vec![0, 1]),
                (Orientation::Horizontal, 32, vec![2, 3]),
                (Orientation::Horizontal, 32, vec![4]),
            ]
        );
    }

    #[test]
    fn plan_batches_exact_grouping_uses_true_frame_widths() {
        let lines = vec![horizontal(10.0); 3];
        let plan = plan_for(
            &lines,
            &[Some(25), Some(26), Some(27)],
            Grouping::Exact,
            32,
            4,
            HUGE_BUDGET,
        )
        .unwrap();
        assert_eq!(
            planned_shapes(&plan),
            vec![
                (Orientation::Horizontal, 25, vec![0]),
                (Orientation::Horizontal, 26, vec![1]),
                (Orientation::Horizontal, 27, vec![2]),
            ]
        );

        let plan = plan_for(
            &lines,
            &[Some(25), Some(25), Some(25)],
            Grouping::Exact,
            32,
            2,
            HUGE_BUDGET,
        )
        .unwrap();
        assert_eq!(
            planned_shapes(&plan),
            vec![
                (Orientation::Horizontal, 25, vec![0, 1]),
                (Orientation::Horizontal, 25, vec![2]),
            ]
        );
    }

    #[test]
    fn plan_batches_enforces_retained_budget_boundaries() {
        let lines = vec![horizontal(10.0); 4];
        let frames = [Some(24), Some(24), Some(24), Some(24)];
        let per_item = MemoryModel::request_bytes(1, 24).unwrap();

        let plan = plan_for(
            &lines,
            &frames,
            Grouping::Bucket,
            32,
            1,
            MemoryBudget {
                inflight: usize::MAX,
                retained: per_item,
            },
        )
        .unwrap();
        assert_eq!(
            planned_shapes(&plan),
            vec![
                (Orientation::Horizontal, 24, vec![0]),
                (Orientation::Horizontal, 24, vec![1]),
                (Orientation::Horizontal, 24, vec![2]),
                (Orientation::Horizontal, 24, vec![3]),
            ]
        );

        let err = plan_for(
            &lines,
            &frames,
            Grouping::Bucket,
            32,
            1,
            MemoryBudget {
                inflight: usize::MAX,
                retained: per_item - 1,
            },
        )
        .unwrap_err();
        assert!(matches!(err, OronoError::BudgetExceeded(_)), "{err:?}");

        let two_items = MemoryModel::request_bytes(2, 24).unwrap();
        let plan = plan_for(
            &lines[..2],
            &frames[..2],
            Grouping::Bucket,
            32,
            1,
            MemoryBudget {
                inflight: usize::MAX,
                retained: two_items,
            },
        )
        .unwrap();
        assert_eq!(
            planned_shapes(&plan),
            vec![(Orientation::Horizontal, 24, vec![0, 1])]
        );

        let err = plan_for(
            &[horizontal(10.0)],
            &[Some(usize::MAX)],
            Grouping::Exact,
            32,
            1,
            HUGE_BUDGET,
        )
        .unwrap_err();
        assert!(matches!(err, OronoError::BudgetExceeded(_)), "{err:?}");
    }

    #[test]
    fn plan_batches_computes_inflight_window_from_the_largest_request() {
        let lines = [horizontal(10.0), vertical(20.0)];
        let frames = [Some(24), Some(24)];
        let budget = MemoryBudget {
            inflight: RECOGNIZER_INFLIGHT_BUDGET_BYTES,
            retained: usize::MAX,
        };
        let plan = plan_for(&lines, &frames, Grouping::Bucket, 32, 4, budget).unwrap();
        let max_request = MemoryModel::estimated_request_bytes(1, 24);
        assert_eq!(
            plan.inflight,
            inflight_window(4, max_request, budget.inflight)
        );

        let serial = plan_for(
            &lines,
            &frames,
            Grouping::Bucket,
            32,
            4,
            MemoryBudget {
                inflight: 1,
                retained: usize::MAX,
            },
        )
        .unwrap();
        assert_eq!(serial.inflight, 1);

        let empty = plan_for(&lines, &[None, None], Grouping::Bucket, 32, 4, HUGE_BUDGET).unwrap();
        assert!(empty.batches.is_empty());
        assert_eq!(empty.inflight, 4);
    }

    /// Reference O(n^2) grouping implementation kept in tests to pin the
    /// linear `plan_batches` output (batches, order, inflight and errors).
    fn reference_plan_batches(
        lines: &[DetectedLine],
        crop_frames: &[Option<usize>],
        config: &OronoConfig,
        grouping: Grouping,
        parallelism: usize,
        budget: MemoryBudget,
    ) -> Result<BatchPlan, OronoError> {
        let mut groups: Vec<((Orientation, usize), Vec<usize>, bool)> = Vec::new();
        for (index, (line, frames)) in lines.iter().zip(crop_frames).enumerate() {
            if let Some(frames) = *frames {
                let key = (line.orientation, grouping.frames(frames));
                match groups.iter_mut().find(|(k, _, _)| *k == key) {
                    Some((_, members, mixed_frames)) => {
                        if let Some(&first) = members.first() {
                            let first_frames = crop_frames.get(first).copied().flatten();
                            if first_frames != Some(frames) {
                                *mixed_frames = true;
                            }
                        }
                        members.push(index);
                    }
                    None => groups.push((key, vec![index], false)),
                }
            }
        }
        let mut batches = Vec::new();
        for ((orientation, frames), members, mixed_frames) in &groups {
            let parallel_chunk_size = if *mixed_frames && members.len() <= parallelism {
                members.len()
            } else {
                members.len().div_ceil(parallelism).max(1)
            };
            let chunk_size = config
                .max_batch_size
                .min(parallel_chunk_size)
                .min(max_items_within_budget(*frames, budget.retained))
                .max(1);
            for chunk in members.chunks(chunk_size) {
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

    #[test]
    fn plan_batches_preserves_first_seen_group_order_and_member_order_across_orientations() {
        // Interleave three keys (H/32, V/24, V/40) and revisit each later while
        // also mixing original frame lengths inside the 24 and 32 buckets.
        let lines = [
            horizontal(10.0),
            vertical(20.0),
            vertical(30.0),
            horizontal(40.0),
            vertical(50.0),
            horizontal(60.0),
            vertical(70.0),
        ];
        let frames = [
            Some(25),
            Some(24),
            Some(33),
            Some(26),
            Some(23),
            Some(27),
            Some(39),
        ];
        let plan = plan_for(&lines, &frames, Grouping::Bucket, 4, 8, HUGE_BUDGET).unwrap();
        assert_eq!(
            planned_shapes(&plan),
            vec![
                (Orientation::Horizontal, 32, vec![0, 3, 5]),
                (Orientation::Vertical, 24, vec![1, 4]),
                (Orientation::Vertical, 40, vec![2, 6]),
            ]
        );

        // Exact grouping splits by true frame count, still in first-seen order.
        let exact = plan_for(&lines, &frames, Grouping::Exact, 8, 8, HUGE_BUDGET).unwrap();
        assert_eq!(
            planned_shapes(&exact),
            vec![
                (Orientation::Horizontal, 25, vec![0]),
                (Orientation::Vertical, 24, vec![1]),
                (Orientation::Vertical, 33, vec![2]),
                (Orientation::Horizontal, 26, vec![3]),
                (Orientation::Vertical, 23, vec![4]),
                (Orientation::Horizontal, 27, vec![5]),
                (Orientation::Vertical, 39, vec![6]),
            ]
        );
    }

    #[test]
    fn plan_batches_matches_reference_for_many_lines_and_errors() {
        let mut lines = Vec::with_capacity(1000);
        let mut crop_frames = Vec::with_capacity(1000);
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 32) as usize
        };
        for index in 0..1000 {
            let orientation = if next() % 2 == 0 {
                Orientation::Horizontal
            } else {
                Orientation::Vertical
            };
            let line = match orientation {
                Orientation::Horizontal => horizontal(index as f32),
                Orientation::Vertical => vertical(index as f32),
            };
            lines.push(line);
            let frames = if next() % 10 == 0 {
                None
            } else {
                // 1..=64 frames yields several buckets and mixed lengths within
                // buckets (for example 25..=32 in the 32-frame bucket).
                Some(1 + next() % 64)
            };
            crop_frames.push(frames);
        }

        let retained_small = MemoryModel::request_bytes(2, 32).unwrap();
        for &(grouping, max_batch_size, parallelism, budget) in &[
            (Grouping::Bucket, 32, 4, HUGE_BUDGET),
            (Grouping::Bucket, 7, 3, HUGE_BUDGET),
            (Grouping::Bucket, 1, 1, HUGE_BUDGET),
            (Grouping::Exact, 32, 8, HUGE_BUDGET),
            (
                Grouping::Bucket,
                32,
                4,
                MemoryBudget {
                    inflight: RECOGNIZER_INFLIGHT_BUDGET_BYTES,
                    retained: usize::MAX,
                },
            ),
            (
                Grouping::Bucket,
                32,
                4,
                MemoryBudget {
                    inflight: usize::MAX,
                    retained: retained_small,
                },
            ),
            (
                Grouping::Exact,
                32,
                4,
                MemoryBudget {
                    inflight: usize::MAX,
                    retained: retained_small,
                },
            ),
        ] {
            let config = OronoConfig {
                max_batch_size,
                ..OronoConfig::default()
            };
            let expected = reference_plan_batches(
                &lines,
                &crop_frames,
                &config,
                grouping,
                parallelism,
                budget,
            )
            .map_err(|err| err.to_string());
            let actual = plan_batches(&lines, &crop_frames, &config, grouping, parallelism, budget)
                .map_err(|err| err.to_string());
            assert_eq!(
                actual, expected,
                "mismatch for grouping={grouping:?}, max_batch_size={max_batch_size}, \
                 parallelism={parallelism}, budget={budget:?}"
            );
        }

        // Explicit budget-too-small error parity.
        let error_budget = MemoryBudget {
            inflight: usize::MAX,
            retained: MemoryModel::request_bytes(1, 64).unwrap() - 1,
        };
        let expected = reference_plan_batches(
            &lines,
            &crop_frames,
            &OronoConfig::default(),
            Grouping::Exact,
            4,
            error_budget,
        )
        .unwrap_err()
        .to_string();
        let actual = plan_batches(
            &lines,
            &crop_frames,
            &OronoConfig::default(),
            Grouping::Exact,
            4,
            error_budget,
        )
        .unwrap_err()
        .to_string();
        assert_eq!(actual, expected);
    }

    /// Real-model bucket/exact parity check (ignored by default).
    ///
    /// Needs the official ONNX models in `ORONO_MODELS_DIR` (default
    /// `./orono-tiny-models`) and a rendered page in `ORONO_E2E_PAGE` (default
    /// `/tmp/orono-e2e/page.png`; any page from
    /// `scripts/generate_synthetic_eval.py`, e.g.
    /// `eval-local/synthetic/mixed/page_01.png`, works). Run with:
    ///
    /// ```sh
    /// ORONO_E2E_PAGE=eval-local/synthetic/mixed/page_01.png \
    ///   cargo test --release --lib -- --ignored --nocapture real_model_bucket
    /// ```
    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR and a fixture page"]
    fn real_model_bucket_and_exact_grouping_agree_line_by_line() {
        // Bucket padding changes the input width, which changes the model's
        // effective boundary context and `tract`'s shape-specific kernels, so
        // per-frame softmax probabilities are not bit-stable between modes.
        // Text equality is the strict check; this bound only catches gross drift.
        const CONFIDENCE_TOLERANCE: f32 = 5e-2;

        let models = std::env::var("ORONO_MODELS_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from("orono-tiny-models"));
        assert!(
            models.exists(),
            "models dir not found: {}",
            models.display()
        );
        let page = std::env::var("ORONO_E2E_PAGE")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from("/tmp/orono-e2e/page.png"));
        if !page.exists() {
            eprintln!("skipping: fixture page not found (set ORONO_E2E_PAGE)");
            return;
        }

        let mut ocr =
            OronoOcr::from_dir(&models, OronoConfig::default()).expect("engine must load");
        ocr.warmup().expect("warmup must succeed");
        let image = image::open(&page).expect("fixture page must decode");
        let detected = ocr.detect(&image).expect("detection must succeed");
        assert!(
            !detected.is_empty(),
            "fixture page must yield detected lines"
        );
        let vocab = ocr.vocab.clone().expect("engine must load a vocabulary");

        let bucket = recognize_lines_with(
            ocr.backend.as_mut(),
            &vocab,
            &image,
            &detected,
            &ocr.config,
            Grouping::Bucket,
        )
        .expect("bucket recognition must succeed");
        let exact = recognize_lines_with(
            ocr.backend.as_mut(),
            &vocab,
            &image,
            &detected,
            &ocr.config,
            Grouping::Exact,
        )
        .expect("exact recognition must succeed");

        assert_eq!(bucket.len(), exact.len(), "line count");
        let mut worst = (0usize, 0.0f32, 0.0f32, 0.0f32);
        for (index, (b, e)) in bucket.iter().zip(&exact).enumerate() {
            let diff = (b.recognition_confidence - e.recognition_confidence).abs();
            if diff > worst.1 {
                worst = (
                    index,
                    diff,
                    b.recognition_confidence,
                    e.recognition_confidence,
                );
            }
            assert_eq!(b.orientation, e.orientation, "line {index} orientation");
            assert_eq!(b.text, e.text, "line {index} text");
            assert!(
                diff <= CONFIDENCE_TOLERANCE,
                "line {index} confidence diff {diff} exceeds {CONFIDENCE_TOLERANCE} ({} vs {})",
                b.recognition_confidence,
                e.recognition_confidence
            );
        }
        println!(
            "{} lines on {}: bucket/exact text agree, worst confidence diff {:e} at line {} ({} vs {})",
            bucket.len(),
            page.display(),
            worst.1,
            worst.0,
            worst.2,
            worst.3
        );
    }
}
