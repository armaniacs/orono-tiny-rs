use crate::error::OronoError;
use crate::loader::ModelBundle;
use crate::types::{Orientation, RuntimeKind};

#[cfg(feature = "ort")]
mod ort;
#[cfg(feature = "tract")]
mod tract;

#[cfg(feature = "ort")]
pub(crate) use ort::OrtBackend;
#[cfg(feature = "tract")]
pub(crate) use tract::TractBackend;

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

/// Maximum number of concretized recognizer plans kept per backend instance.
///
/// Bounds the `(orientation, batch, frames)` plan cache so long-running processes
/// cannot grow memory without limit; the least-recently-inserted entry is evicted.
#[cfg(feature = "tract")]
pub(crate) const MAX_PLAN_CACHE_ENTRIES: usize = 16;
/// Representative recognizer frame counts exercised by [`crate::OronoOcr::warmup`].
pub(crate) const WARMUP_FRAMES: [usize; 2] = [8, 32];

/// One prepared recognizer inference call.
///
/// The request owns its packed input so runtime backends may execute independent
/// calls on scoped worker threads without borrowing temporary buffers.
pub(crate) struct RecognizerBatch {
    pub orientation: Orientation,
    pub batch: usize,
    pub frames: usize,
    pub input: Vec<f32>,
}

/// Checks that a loaded ONNX model exposes every required output name.
///
/// Catches wiring mistakes early (for example, passing recognizer bytes as the
/// detector) before any inference runs.
#[cfg(any(feature = "tract", feature = "ort"))]
pub(crate) fn require_output_names(
    model: &str,
    available: &[String],
    required: &[&str],
) -> Result<(), OronoError> {
    for name in required {
        if !available.iter().any(|entry| entry == name) {
            return Err(OronoError::BackendInit(format!(
                "{model} is missing required output {name:?} \
                 (available outputs: {available:?})"
            )));
        }
    }
    Ok(())
}

/// Builds the configured [`InferenceBackend`] from an already verified bundle.
///
/// Returns [`OronoError::UnsupportedRuntime`] when the requested runtime was not
/// compiled into this build, and [`OronoError::BackendInit`] when the model bytes
/// fail to parse, miss required inputs/outputs, or cannot be optimized.
pub(crate) fn create_backend(
    runtime: RuntimeKind,
    bundle: &ModelBundle,
    intra_threads: Option<usize>,
) -> Result<Box<dyn InferenceBackend>, OronoError> {
    match runtime {
        RuntimeKind::Tract => {
            #[cfg(feature = "tract")]
            {
                TractBackend::from_bundle(bundle)
                    .map(|backend| Box::new(backend) as Box<dyn InferenceBackend>)
            }
            #[cfg(not(feature = "tract"))]
            {
                let _ = bundle;
                Err(OronoError::UnsupportedRuntime(RuntimeKind::Tract))
            }
        }
        RuntimeKind::Ort => {
            #[cfg(feature = "ort")]
            {
                OrtBackend::from_bundle(bundle, intra_threads)
                    .map(|backend| Box::new(backend) as Box<dyn InferenceBackend>)
            }
            #[cfg(not(feature = "ort"))]
            {
                let _ = (bundle, intra_threads);
                Err(OronoError::UnsupportedRuntime(RuntimeKind::Ort))
            }
        }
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

    /// Maximum number of independent recognizer batches this backend can run
    /// concurrently. Backends that do not provide safe concurrent inference
    /// retain the serial default.
    fn recognizer_parallelism(&self) -> usize {
        1
    }

    /// Runs independent recognizer requests, returning results in request order.
    ///
    /// The default implementation is serial. Backends with immutable,
    /// thread-safe execution plans may override this method.
    fn run_recognizer_batches(
        &mut self,
        batches: Vec<RecognizerBatch>,
    ) -> Vec<Result<(usize, Vec<f32>), OronoError>> {
        batches
            .into_iter()
            .map(|request| {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.run_recognizer(
                        request.orientation,
                        request.batch,
                        request.frames,
                        &request.input,
                    )
                }))
                .unwrap_or_else(|_| {
                    Err(OronoError::Inference(
                        "parallel worker panicked".to_string(),
                    ))
                })
            })
            .collect()
    }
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

    #[cfg(any(feature = "tract", feature = "ort"))]
    #[test]
    fn require_output_names_accepts_contract_and_reports_missing_output() {
        let available = vec![
            "lem".to_string(),
            "page_tokens".to_string(),
            "text_logits".to_string(),
            "image_logits".to_string(),
        ];
        assert!(require_output_names("koume", &available, &["text_logits"]).is_ok());
        assert!(require_output_names("koume", &available, &["lem", "page_tokens"]).is_ok());

        let err =
            require_output_names("koume", &["logits".to_string()], &["text_logits"]).unwrap_err();
        match err {
            OronoError::BackendInit(message) => {
                assert!(message.contains("koume"));
                assert!(message.contains("text_logits"));
            }
            other => panic!("expected BackendInit, got {other:?}"),
        }
    }
}
