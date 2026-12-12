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

/// Appends one rectified crop to a batch buffer, padding the long axis with
/// white (`0.0`) up to `bucket_frames`.
fn append_padded_crop(
    packed: &mut Vec<f32>,
    crop: &rectify::RectifiedLine,
    orientation: Orientation,
    bucket_frames: usize,
) {
    let target_frames = bucket_frames.max(crop.frames);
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
            let key = (line.orientation, frame_bucket(c.frames));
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
                        append_padded_crop(&mut packed, crop, *orientation, *frames);
                    }
                }
                RecognizerBatch {
                    orientation: *orientation,
                    batch: members.len(),
                    frames: *frames,
                    input: packed,
                }
            })
            .collect();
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
    fn bucket_padding_appends_white_along_each_orientations_long_axis() {
        let crop = rectify::RectifiedLine {
            frames: 2,
            data: (1..=(2 * KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE))
                .map(|value| value as f32)
                .collect(),
        };

        let mut vertical = Vec::new();
        append_padded_crop(&mut vertical, &crop, Orientation::Vertical, 4);
        assert_eq!(
            vertical.len(),
            4 * KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE
        );
        assert_eq!(&vertical[..crop.data.len()], &crop.data[..]);
        assert!(vertical[crop.data.len()..]
            .iter()
            .all(|value| *value == 0.0));

        let mut horizontal = Vec::new();
        append_padded_crop(&mut horizontal, &crop, Orientation::Horizontal, 4);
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
}
