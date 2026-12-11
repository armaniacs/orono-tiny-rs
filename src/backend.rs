use crate::error::OronoError;
use crate::types::Orientation;

// Runtime crate dependencies are validated in Phase 0 spike (PBI-002) and wired into
// concrete `InferenceBackend` implementations in PBI-006.
#[cfg(feature = "ort")]
use ort as _;
#[cfg(feature = "tract")]
use tract_onnx as _;

/// Fixed square input resolution for `koume_int8_light.onnx`.
#[allow(dead_code)]
pub(crate) const KOUME_INPUT_SIZE: usize = 1024;
/// Fixed short side length (pixels) for `kibinago_{v,h}_int8.onnx`.
#[allow(dead_code)]
pub(crate) const KIBINAGO_SHORT_SIDE: usize = 64;
/// Frame stride (pixels) for `kibinago_{v,h}_int8.onnx` padding (`length = frames * 16`).
#[allow(dead_code)]
pub(crate) const KIBINAGO_FRAME_WIDTH: usize = 16;
/// Number of vocabulary entries in `vocab.json` (index 0 = CTC blank + 8,707 characters).
#[allow(dead_code)]
pub(crate) const VOCAB_SIZE: usize = 8708;

/// Computes the expected Kibinago output time-step dimension from input `length`.
///
/// Mirrors the ONNX symbolic expression:
/// `floor(floor(floor(floor(length / 2 - 1 / 2) / 2) / 2) / 2) + 1`
/// for `length >= 1` (and returns `0` when `length == 0`).
#[allow(dead_code)]
pub(crate) fn kibinago_output_steps(length: usize) -> usize {
    if length == 0 {
        return 0;
    }
    let s1 = (length - 1) / 2;
    let s2 = s1 / 2;
    let s3 = s2 / 2;
    let s4 = s3 / 2;
    s4 + 1
}

/// Validates that a Koume `text_logits` output tensor matches `[1, 2, 1024, 1024]`.
#[allow(dead_code)]
pub(crate) fn validate_koume_text_logits_shape(shape: &[usize]) -> Result<(), OronoError> {
    let expected = [1, 2, KOUME_INPUT_SIZE, KOUME_INPUT_SIZE];
    if shape == expected {
        Ok(())
    } else {
        Err(OronoError::Inference(format!(
            "unexpected koume text_logits shape: expected {expected:?}, got {shape:?}"
        )))
    }
}

/// Validates that a Kibinago `logits` output tensor matches `[batch, T, 8708]`
/// where `T == kibinago_output_steps(length)`.
#[allow(dead_code)]
pub(crate) fn validate_kibinago_logits_shape(
    shape: &[usize],
    batch: usize,
    length: usize,
) -> Result<usize, OronoError> {
    let expected_steps = kibinago_output_steps(length);
    let expected = [batch, expected_steps, VOCAB_SIZE];
    if shape == expected {
        Ok(expected_steps)
    } else {
        Err(OronoError::Inference(format!(
            "unexpected kibinago logits shape: expected {expected:?}, got {shape:?}"
        )))
    }
}

/// Internal abstraction over ONNX inference runtimes (`tract`, `ort`, or test mocks).
pub(crate) trait InferenceBackend: Send {
    /// Runs the Koume detector on a single 1024x1024 letterboxed image.
    ///
    /// - `x`: NCHW `float32` tensor of shape `[1, 3, 1024, 1024]`
    /// - `valid`: `bool` tensor of shape `[1, 1024, 1024]`
    ///
    /// Returns `text_logits` of shape `[1, 2, 1024, 1024]` flattened in row-major order.
    #[allow(dead_code)]
    fn run_detector(&mut self, x: &[f32], valid: &[bool]) -> Result<Vec<f32>, OronoError>;

    /// Runs the vertical or horizontal Kibinago recognizer on a batch of rectified line crops.
    ///
    /// - `orientation`: selects vertical (`[batch, 1, frames*16, 64]`) or horizontal
    ///   (`[batch, 1, 64, frames*16]`)
    /// - `batch`: batch size (`>= 1`)
    /// - `frames`: padded frame count (`length = frames * 16`)
    /// - `x`: flattened NCHW `float32` input tensor
    ///
    /// Returns `(time_steps, logits)` where `logits` has length `batch * time_steps * 8708`.
    #[allow(dead_code)]
    fn run_recognizer(
        &mut self,
        orientation: Orientation,
        batch: usize,
        frames: usize,
        x: &[f32],
    ) -> Result<(usize, Vec<f32>), OronoError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kibinago_output_steps_matches_onnx_contract() {
        assert_eq!(kibinago_output_steps(0), 0);
        assert_eq!(kibinago_output_steps(1), 1);
        assert_eq!(kibinago_output_steps(16), 1);
        assert_eq!(kibinago_output_steps(17), 2);
        assert_eq!(kibinago_output_steps(64), 4);
        assert_eq!(kibinago_output_steps(128), 8);
        assert_eq!(kibinago_output_steps(256), 16);
        assert_eq!(kibinago_output_steps(512), 32);
        for frames in 1..=64 {
            assert_eq!(kibinago_output_steps(frames * KIBINAGO_FRAME_WIDTH), frames);
        }
    }

    #[test]
    fn validate_koume_shape_accepts_contract_and_rejects_mismatch() {
        assert!(validate_koume_text_logits_shape(&[1, 2, 1024, 1024]).is_ok());
        assert!(validate_koume_text_logits_shape(&[1, 1, 1024, 1024]).is_err());
        assert!(validate_koume_text_logits_shape(&[2, 1024, 1024]).is_err());
    }

    #[test]
    fn validate_kibinago_shape_accepts_contract_and_rejects_mismatch() {
        assert_eq!(
            validate_kibinago_logits_shape(&[2, 8, 8708], 2, 128).unwrap(),
            8
        );
        assert!(validate_kibinago_logits_shape(&[2, 8, 8707], 2, 128).is_err());
        assert!(validate_kibinago_logits_shape(&[2, 7, 8708], 2, 128).is_err());
        assert!(validate_kibinago_logits_shape(&[1, 8, 8708], 2, 128).is_err());
    }
}
