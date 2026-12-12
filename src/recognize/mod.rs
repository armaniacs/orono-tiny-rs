//! Kibinago line recognition: rectification, bucketed batching and CTC decoding.

mod ctc;
mod rectify;

use image::DynamicImage;

use crate::backend::{InferenceBackend, KIBINAGO_FRAME_WIDTH, VOCAB_SIZE};
use crate::config::OronoConfig;
use crate::error::OronoError;
use crate::types::{DetectedLine, Orientation, TextLine};
use crate::vocab::Vocab;

/// Recognizes `lines` and returns one [`TextLine`] per input line, in input order.
///
/// Lines sharing `(orientation, frames)` are batched up to `config.max_batch_size`.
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

    let mut results: Vec<(String, f32)> = vec![(String::new(), 0.0); lines.len()];
    let mut crops: Vec<Option<rectify::RectifiedLine>> = Vec::with_capacity(lines.len());
    // Groups keep first-seen order so backend calls are deterministic.
    let mut groups: Vec<((Orientation, usize), Vec<usize>)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let crop = if width == 0 || height == 0 {
            None
        } else {
            rectify::rectify_line(&gray, width, height, &line.quad, line.orientation)
        };
        if let Some(c) = &crop {
            let key = (line.orientation, c.frames);
            match groups.iter_mut().find(|(k, _)| *k == key) {
                Some((_, members)) => members.push(index),
                None => groups.push((key, vec![index])),
            }
        }
        crops.push(crop);
    }

    for ((orientation, frames), members) in &groups {
        for chunk in members.chunks(config.max_batch_size) {
            let per_item = frames * KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE;
            let mut packed = Vec::with_capacity(chunk.len() * per_item);
            for &index in chunk {
                if let Some(crop) = &crops[index] {
                    packed.extend_from_slice(&crop.data);
                }
            }
            let (steps, logits) =
                backend.run_recognizer(*orientation, chunk.len(), *frames, &packed)?;
            let expected = chunk.len() * steps * VOCAB_SIZE;
            if logits.len() != expected {
                return Err(OronoError::UnexpectedOutputShape {
                    expected: format!(
                        "[{}, {steps}, {VOCAB_SIZE}] ({expected} values)",
                        chunk.len()
                    ),
                    actual: format!("{} values", logits.len()),
                });
            }
            for (slot, &index) in chunk.iter().enumerate() {
                let row = &logits[slot * steps * VOCAB_SIZE..(slot + 1) * steps * VOCAB_SIZE];
                // `steps` is the number of output time steps from the ONNX model. It can
                // theoretically exceed `frames` due to rounding in the output length formula
                // (see `kibinago_output_steps`). We decode at most `frames` steps so the CTC
                // prefix matches the input frame count.
                results[index] = ctc::greedy_decode(row, steps.min(*frames), VOCAB_SIZE, vocab);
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
    }

    impl InferenceBackend for RecordingBackend {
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
                    if t == 0 && !self.blank_only {
                        let token = 1
                            + item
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
        line(
            [[10.0, y], [130.0, y], [130.0, y + 20.0], [10.0, y + 20.0]],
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
