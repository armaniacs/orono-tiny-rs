//! Kibinago line recognition: rectification, bucketed batching and CTC decoding.

mod ctc;
mod rectify;

use image::DynamicImage;

use crate::backend::{InferenceBackend, RecognizerBatch, KIBINAGO_FRAME_WIDTH, VOCAB_SIZE};
use crate::config::OronoConfig;
use crate::error::OronoError;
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

/// Internal grouping strategy for recognizer batches.
///
/// Production always uses [`Grouping::Bucket`]. [`Grouping::Exact`] keeps every
/// line at its true frame count and exists only so tests can compare bucketed
/// and exact inference on the same input; it is not part of the public API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Grouping {
    /// Round each line up to [`FRAME_BUCKET_SIZE`] frames so nearby lengths batch.
    Bucket,
    /// Keep each line's rectified frame count unchanged.
    ///
    /// Only constructed from `#[cfg(test)]` parity tests.
    #[cfg_attr(not(test), allow(dead_code))]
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
    let target_frames = bucket_frames;
    match orientation {
        Orientation::Vertical => {
            packed.extend_from_slice(&crop.data);
            let padding = (target_frames - crop.frames)
                * KIBINAGO_FRAME_WIDTH
                * crate::backend::KIBINAGO_SHORT_SIDE;
            packed.resize(packed.len() + padding, 0.0);
        }
        Orientation::Horizontal => {
            let source_width = crop.frames * KIBINAGO_FRAME_WIDTH;
            let target_width = target_frames * KIBINAGO_FRAME_WIDTH;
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
pub(crate) fn recognize_lines(
    backend: &mut dyn InferenceBackend,
    vocab: &Vocab,
    image: &DynamicImage,
    lines: &[DetectedLine],
    config: &OronoConfig,
) -> Result<Vec<TextLine>, OronoError> {
    recognize_lines_with(backend, vocab, image, lines, config, Grouping::Bucket)
}

/// Implementation of [`recognize_lines`] with an explicit grouping strategy.
///
/// `grouping` only changes the batching key (and therefore the padded tensor
/// width); rectification, decoding and the returned line order are identical.
pub(crate) fn recognize_lines_with(
    backend: &mut dyn InferenceBackend,
    vocab: &Vocab,
    image: &DynamicImage,
    lines: &[DetectedLine],
    config: &OronoConfig,
    grouping: Grouping,
) -> Result<Vec<TextLine>, OronoError> {
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let (width, height) = (image.width() as usize, image.height() as usize);
    let gray = rectify::to_gray(image.to_rgb8().as_raw());
    let parallelism = backend.recognizer_parallelism().max(1);

    let mut results: Vec<(String, f32)> = vec![(String::new(), 0.0); lines.len()];
    let crops: Vec<Option<rectify::RectifiedLine>> = map_ordered(lines, parallelism, |line| {
        Ok(if width == 0 || height == 0 {
            None
        } else {
            rectify::rectify_line(&gray, width, height, &line.quad, line.orientation)
        })
    })
    .into_iter()
    .collect::<Result<_, _>>()?;
    // Groups keep first-seen order so backend calls are deterministic. The
    // boolean records whether the bucket contains more than one original frame
    // length; only those groups need to stay together to realize batching.
    let mut groups: Vec<((Orientation, usize), Vec<usize>, bool)> = Vec::new();
    for (index, (line, crop)) in lines.iter().zip(&crops).enumerate() {
        if let Some(c) = crop {
            let key = (line.orientation, grouping.frames(c.frames));
            match groups.iter_mut().find(|(k, _, _)| *k == key) {
                Some((_, members, mixed_frames)) => {
                    if let Some(&first) = members.first() {
                        let first_frames = crops[first].as_ref().map(|crop| crop.frames);
                        if first_frames != Some(c.frames) {
                            *mixed_frames = true;
                        }
                    }
                    members.push(index);
                }
                None => groups.push((key, vec![index], false)),
            }
        }
    }
    let mut batch_jobs = Vec::new();
    for ((orientation, frames), members, mixed_frames) in &groups {
        // Keep small mixed-length groups in one batch: splitting them into
        // single-line calls would discard the bucketing benefit. Same-length
        // groups retain PBI-16's parallel splitting behavior.
        let parallel_chunk_size = if *mixed_frames && members.len() <= parallelism {
            members.len()
        } else {
            members.len().div_ceil(parallelism).max(1)
        };
        let chunk_size = config.max_batch_size.min(parallel_chunk_size).max(1);
        for chunk in members.chunks(chunk_size) {
            batch_jobs.push((*orientation, *frames, chunk.to_vec()));
        }
    }

    for jobs in batch_jobs.chunks(parallelism) {
        let requests: Vec<RecognizerBatch> = jobs
            .iter()
            .map(|(orientation, frames, members)| {
                let per_item = frames * KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE;
                let mut packed = Vec::with_capacity(members.len() * per_item);
                for &index in members {
                    if let Some(crop) = &crops[index] {
                        append_padded_crop(&mut packed, crop, *orientation, *frames)?;
                    }
                }
                Ok(RecognizerBatch {
                    orientation: *orientation,
                    batch: members.len(),
                    frames: *frames,
                    input: packed,
                })
            })
            .collect::<Result<_, OronoError>>()?;
        let outputs = backend.run_recognizer_batches(requests);
        if outputs.len() != jobs.len() {
            return Err(OronoError::Inference(format!(
                "recognizer backend returned {} results for {} batch requests",
                outputs.len(),
                jobs.len()
            )));
        }

        for (output, (_, _frames, members)) in outputs.into_iter().zip(jobs) {
            let (steps, logits) = output?;
            let expected = members.len() * steps * VOCAB_SIZE;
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
                let original_frames = crops[*index].as_ref().map(|crop| crop.frames).unwrap_or(0);
                // `steps` is the number of output time steps from the ONNX model. It can
                // theoretically exceed the input frame count due to rounding in the output
                // length formula (see `kibinago_output_steps`). Decode only the original
                // line's prefix so bucket padding cannot append characters.
                Ok((
                    *index,
                    ctc::greedy_decode(row, steps.min(original_frames), VOCAB_SIZE, vocab),
                ))
            });
            for decoded_line in decoded {
                let (index, decoded_line) = decoded_line?;
                results[index] = decoded_line;
            }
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
    use crate::OronoOcr;

    type Calls = std::sync::Arc<std::sync::Mutex<Vec<(Orientation, usize, usize, usize)>>>;

    #[derive(Default)]
    struct RecordingBackend {
        calls: Calls,
        wrong_length: bool,
        blank_only: bool,
        fail: bool,
        parallelism: usize,
        mark_each_step: bool,
    }

    impl InferenceBackend for RecordingBackend {
        fn recognizer_parallelism(&self) -> usize {
            self.parallelism.max(1)
        }

        fn run_detector(&mut self, _x: &[f32], _valid: &[bool]) -> Result<Vec<f32>, OronoError> {
            Err(OronoError::Inference("unused".to_string()))
        }

        fn run_recognizer(
            &mut self,
            orientation: Orientation,
            batch: usize,
            frames: usize,
            x: &[f32],
        ) -> Result<(usize, Vec<f32>), OronoError> {
            if self.fail {
                return Err(OronoError::Inference("must not be called".to_string()));
            }
            self.calls
                .lock()
                .unwrap()
                .push((orientation, batch, frames, x.len()));
            let steps = frames;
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
            if self.wrong_length {
                logits.pop();
            }
            Ok((steps, logits))
        }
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

        fn run_detector(&mut self, _x: &[f32], _valid: &[bool]) -> Result<Vec<f32>, OronoError> {
            Err(OronoError::Inference("unused".to_string()))
        }

        fn run_recognizer(
            &mut self,
            _orientation: Orientation,
            _batch: usize,
            _frames: usize,
            _x: &[f32],
        ) -> Result<(usize, Vec<f32>), OronoError> {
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
            OronoError::Inference(ref message) if message == "parallel worker panicked"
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

        let mut bucket_backend = RecordingBackend {
            parallelism: 4,
            ..RecordingBackend::default()
        };
        let bucket_calls = bucket_backend.calls.clone();
        recognize_lines_with(
            &mut bucket_backend,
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

        let mut exact_backend = RecordingBackend {
            parallelism: 4,
            ..RecordingBackend::default()
        };
        let exact_calls = exact_backend.calls.clone();
        recognize_lines_with(
            &mut exact_backend,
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
    fn exact_grouping_matches_recognizing_each_line_alone() {
        let vocab = test_vocab();
        let image = page();
        let config = OronoConfig::default();
        let lines = [
            horizontal_width(100.0, 121.0),
            horizontal_width(150.0, 126.0),
            horizontal_width(200.0, 135.0),
        ];
        let mut backend = RecordingBackend {
            mark_each_step: true,
            ..RecordingBackend::default()
        };

        let exact = recognize_lines_with(
            &mut backend,
            &vocab,
            &image,
            &lines,
            &config,
            Grouping::Exact,
        )
        .unwrap();
        assert_eq!(exact.len(), lines.len());
        for (index, line) in lines.iter().enumerate() {
            let alone = recognize_lines(
                &mut backend,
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
