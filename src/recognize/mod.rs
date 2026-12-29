//! Kibinago line recognition: rectification, bucketed batching and CTC decoding.

mod budget;
mod ctc;
mod plan;
mod rectify;

pub(crate) use budget::*;
pub(crate) use plan::*;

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
        // Unrectified lines are never batched, so a batched index must have a
        // frame count; report a broken invariant instead of silently decoding
        // the line as empty text.
        let original_frames = crop_frames[*index].ok_or_else(|| {
            OronoError::Inference(format!(
                "line {index} has no rectified crop for batch decoding"
            ))
        })?;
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
    // Compute each line's geometry once and share it between validation and the
    // warp. Only an enabled ruby filter changes the line set afterwards.
    let geometries = line_geometries(width, height, lines);
    validate_lines_with_geometry(width, height, lines, &geometries, options.budget.retained)?;

    let filtered_lines;
    let filtered_geometries;
    let (lines, geometries): (&[DetectedLine], &[Option<rectify::CropGeometry>]) =
        if config.exclude_ruby_lines {
            filtered_lines = crate::ruby::retain_non_ruby(lines);
            if filtered_lines.is_empty() {
                return Ok(Vec::new());
            }
            filtered_geometries = line_geometries(width, height, &filtered_lines);
            (&filtered_lines[..], &filtered_geometries[..])
        } else {
            (lines, &geometries[..])
        };
    let parallelism = backend.recognizer_parallelism().max(1);

    let mut results: Vec<(String, f32)> = vec![(String::new(), 0.0); lines.len()];
    let jobs: Vec<(&DetectedLine, Option<rectify::CropGeometry>)> =
        lines.iter().zip(geometries.iter().copied()).collect();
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
mod tests;
