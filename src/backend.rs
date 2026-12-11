use crate::error::OronoError;
use crate::types::Orientation;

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
