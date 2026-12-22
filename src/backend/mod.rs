use crate::config::OronoConfig;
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

/// Koume detector input tensor names (`ort` backend).
#[cfg(feature = "ort")]
pub(crate) const DETECTOR_INPUT_X: &str = "x";
#[cfg(feature = "ort")]
pub(crate) const DETECTOR_INPUT_VALID: &str = "valid";
/// Koume detector output kept for the OCR pipeline.
#[cfg(any(feature = "tract", feature = "ort"))]
pub(crate) const DETECTOR_OUTPUT: &str = "text_logits";
/// Canonical Koume outputs; all four must exist so swapped model bytes fail fast.
#[cfg(any(feature = "tract", feature = "ort"))]
pub(crate) const DETECTOR_OUTPUTS: [&str; 4] =
    ["lem", "page_tokens", "text_logits", "image_logits"];
/// Kibinago recognizer input/output tensor names.
#[cfg(feature = "ort")]
pub(crate) const RECOGNIZER_INPUT: &str = "x";
#[cfg(any(feature = "tract", feature = "ort"))]
pub(crate) const RECOGNIZER_OUTPUT: &str = "logits";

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

/// Number of concretized recognizer plans kept per backend instance when
/// `OronoConfig::plan_cache_capacity` is `None`.
///
/// Zero because each concretized plan holds roughly 20 MiB; the shape-generic
/// plans keep peak memory low at some cost in speed on repeated layouts. See
/// `docs/adr/0005-recognizer-plan-cache-option.md`.
#[cfg(feature = "tract")]
pub(crate) const DEFAULT_PLAN_CACHE_CAPACITY: usize = 0;

/// Plan cache capacity that the tests use to exercise the concretized path.
///
/// 32 entries cover every `(orientation, batch, frames)` shape of a mixed page,
/// measured at roughly 0.4-0.5 GiB RSS on a mixed synthetic page in a debug
/// build (upper bound, including allocator retention). See
/// `docs/adr/0002-plan-cache-capacity.md`.
#[cfg(all(feature = "tract", test))]
pub(crate) const MAX_PLAN_CACHE_ENTRIES: usize = 32;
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

/// Single source of truth for recognizer input contracts shared by every backend.
///
/// Requires `batch >= 1`, `frames >= 1` and
/// `input_len == batch * frames * KIBINAGO_FRAME_WIDTH * KIBINAGO_SHORT_SIDE`.
/// Returns the padded sequence length (`frames * KIBINAGO_FRAME_WIDTH`).
#[cfg_attr(not(any(feature = "tract", feature = "ort")), allow(dead_code))]
pub(crate) fn validate_recognizer_input(
    batch: usize,
    frames: usize,
    input_len: usize,
) -> Result<usize, OronoError> {
    if batch == 0 {
        return Err(OronoError::Inference(
            "recognizer batch must be at least 1".to_string(),
        ));
    }
    if frames == 0 {
        return Err(OronoError::Inference(
            "recognizer frames must be at least 1".to_string(),
        ));
    }
    let length = frames
        .checked_mul(KIBINAGO_FRAME_WIDTH)
        .ok_or_else(|| OronoError::Inference("recognizer frame length overflows".to_string()))?;
    let expected = batch
        .checked_mul(length)
        .and_then(|value| value.checked_mul(KIBINAGO_SHORT_SIDE));
    if expected != Some(input_len) {
        return Err(OronoError::Inference(format!(
            "unexpected recognizer input length: expected {}, got {input_len}",
            expected.map_or_else(|| "overflow".to_string(), |value| value.to_string()),
        )));
    }
    Ok(length)
}

/// Single source of truth for the Koume detector input tensor lengths.
///
/// Requires `x_len == 3 * KOUME_INPUT_SIZE * KOUME_INPUT_SIZE` and
/// `valid_len == KOUME_INPUT_SIZE * KOUME_INPUT_SIZE`.
#[cfg(any(feature = "tract", feature = "ort"))]
pub(crate) fn validate_detector_inputs(x_len: usize, valid_len: usize) -> Result<(), OronoError> {
    let expected_x = 3 * KOUME_INPUT_SIZE * KOUME_INPUT_SIZE;
    if x_len != expected_x {
        return Err(OronoError::Inference(format!(
            "unexpected koume input length: expected {expected_x}, got {x_len}"
        )));
    }
    let expected_valid = KOUME_INPUT_SIZE * KOUME_INPUT_SIZE;
    if valid_len != expected_valid {
        return Err(OronoError::Inference(format!(
            "unexpected koume valid-mask length: expected {expected_valid}, got {valid_len}"
        )));
    }
    Ok(())
}

/// Single source of truth for the recognizer `shape4` layout selection.
///
/// Vertical lines use `[batch, 1, length, 64]`; horizontal lines use
/// `[batch, 1, 64, length]`.
#[cfg(any(feature = "tract", feature = "ort"))]
pub(crate) fn recognizer_shape4(
    orientation: Orientation,
    batch: usize,
    length: usize,
) -> [usize; 4] {
    if orientation == Orientation::Vertical {
        [batch, 1, length, KIBINAGO_SHORT_SIDE]
    } else {
        [batch, 1, KIBINAGO_SHORT_SIDE, length]
    }
}

/// NCHW shape of the Koume detector input tensor shared by every backend.
#[cfg(any(feature = "tract", feature = "ort"))]
pub(crate) const fn detector_input_shape() -> [usize; 4] {
    [1, 3, KOUME_INPUT_SIZE, KOUME_INPUT_SIZE]
}

/// Shape of the Koume detector valid mask shared by every backend.
#[cfg(any(feature = "tract", feature = "ort"))]
pub(crate) const fn detector_valid_shape() -> [usize; 3] {
    [1, KOUME_INPUT_SIZE, KOUME_INPUT_SIZE]
}

/// Single wording for a malformed backend input or output tensor.
#[cfg(any(feature = "tract", feature = "ort"))]
pub(crate) fn tensor_error(what: &str, err: impl std::fmt::Display) -> OronoError {
    OronoError::Inference(format!("invalid {what}: {err}"))
}

/// Single wording for a failed inference call.
#[cfg(any(feature = "tract", feature = "ort"))]
pub(crate) fn inference_error(model: &str, err: impl std::fmt::Display) -> OronoError {
    OronoError::Inference(format!("{model} inference failed: {err}"))
}

/// Owned flattened logits handed from an inference backend to decoding.
///
/// The `tract` backend keeps its output `TValue` directly so ownership moves
/// out of the plan run without a full-size `to_vec` copy. The `ort` backend and
/// test mocks store a `Vec<f32>` (one copy from the borrowed ORT output).
#[derive(Debug)]
pub(crate) enum LogitsBuffer {
    Vec(Vec<f32>),
    #[cfg(feature = "tract")]
    Tract(tract_onnx::prelude::TValue),
}

impl LogitsBuffer {
    #[cfg(feature = "tract")]
    pub(crate) fn from_tract(value: tract_onnx::prelude::TValue) -> Self {
        Self::Tract(value)
    }

    /// Borrows the flattened row-major logits.
    pub(crate) fn as_slice(&self) -> &[f32] {
        match self {
            Self::Vec(data) => data.as_slice(),
            #[cfg(feature = "tract")]
            Self::Tract(value) => {
                let plain = value.try_as_plain_ram().expect(
                    "tract logits buffer must have plain storage after extraction validation",
                );
                plain
                    .as_slice::<f32>()
                    .expect("tract logits buffer must hold f32 data after extraction validation")
            }
        }
    }
}

impl std::ops::Deref for LogitsBuffer {
    type Target = [f32];

    fn deref(&self) -> &[f32] {
        self.as_slice()
    }
}

impl From<Vec<f32>> for LogitsBuffer {
    fn from(data: Vec<f32>) -> Self {
        Self::Vec(data)
    }
}

impl PartialEq for LogitsBuffer {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

/// Owned detector logits flattened in row-major order.
pub(crate) type DetectorLogits = LogitsBuffer;

/// Owned recognizer output: padded time steps and flattened row-major logits.
#[derive(Debug, PartialEq)]
pub(crate) struct RecognizerOutput {
    pub(crate) steps: usize,
    pub(crate) logits: LogitsBuffer,
}

impl From<(usize, Vec<f32>)> for RecognizerOutput {
    fn from((steps, logits): (usize, Vec<f32>)) -> Self {
        Self {
            steps,
            logits: LogitsBuffer::Vec(logits),
        }
    }
}

/// Validates the Koume `text_logits` shape and flattened data length.
#[cfg(any(feature = "tract", feature = "ort"))]
pub(crate) fn validate_detector_logits(shape: &[usize], data_len: usize) -> Result<(), OronoError> {
    validate_koume_text_logits_shape(shape)?;
    let expected = 2 * KOUME_INPUT_SIZE * KOUME_INPUT_SIZE;
    if data_len != expected {
        return Err(OronoError::Inference(format!(
            "unexpected koume text_logits data length: expected {expected}, got {data_len}"
        )));
    }
    Ok(())
}

/// Validates the Kibinago `logits` shape and flattened data length, returning
/// the expected number of time steps.
#[cfg(any(feature = "tract", feature = "ort"))]
pub(crate) fn validate_recognizer_logits(
    shape: &[usize],
    data_len: usize,
    batch: usize,
    length: usize,
) -> Result<usize, OronoError> {
    let steps = validate_kibinago_logits_shape(shape, batch, length)?;
    let expected = batch
        .checked_mul(steps)
        .and_then(|value| value.checked_mul(VOCAB_SIZE));
    if expected != Some(data_len) {
        return Err(OronoError::Inference(format!(
            "unexpected kibinago logits data length: expected {}, got {data_len}",
            expected.map_or_else(|| "overflow".to_string(), |value| value.to_string()),
        )));
    }
    Ok(steps)
}

/// Validates the Koume `text_logits` shape and data length, flattening row-major
/// into an owned buffer with a single copy of the borrowed slice.
#[cfg(any(feature = "tract", feature = "ort"))]
#[cfg_attr(not(feature = "ort"), allow(dead_code))]
pub(crate) fn extract_detector_logits(
    shape: &[usize],
    data: &[f32],
) -> Result<DetectorLogits, OronoError> {
    validate_detector_logits(shape, data.len())?;
    Ok(LogitsBuffer::Vec(data.to_vec()))
}

/// Validates the Kibinago `logits` shape and data length, flattening row-major
/// `(batch, steps, 8708)` into an owned buffer with a single copy of the
/// borrowed slice.
#[cfg(any(feature = "tract", feature = "ort"))]
#[cfg_attr(not(feature = "ort"), allow(dead_code))]
pub(crate) fn extract_recognizer_logits(
    shape: &[usize],
    data: &[f32],
    batch: usize,
    length: usize,
) -> Result<RecognizerOutput, OronoError> {
    let steps = validate_recognizer_logits(shape, data.len(), batch, length)?;
    Ok(RecognizerOutput {
        steps,
        logits: LogitsBuffer::Vec(data.to_vec()),
    })
}

/// Runs the detector, converting a backend panic into [`OronoError::Inference`]
/// that keeps the panic payload.
pub(crate) fn run_detector_guarded(
    backend: &dyn InferenceBackend,
    x: &[f32],
    valid: &[bool],
) -> Result<DetectorLogits, OronoError> {
    // AssertUnwindSafe: after a panic the caller propagates the Err and never
    // relies on backend-internal state of this call; inputs are shared slices.
    crate::parallel::catch_with("detector panicked", || backend.run_detector(x, valid))
        .unwrap_or_else(Err)
}

/// Runs the recognizer, converting a backend panic into [`OronoError::Inference`]
/// that keeps the panic payload.
pub(crate) fn run_recognizer_guarded(
    backend: &dyn InferenceBackend,
    orientation: Orientation,
    batch: usize,
    frames: usize,
    x: &[f32],
) -> Result<RecognizerOutput, OronoError> {
    // AssertUnwindSafe: after a panic the caller propagates the Err and never
    // relies on backend-internal state of this call; inputs are shared slices.
    crate::parallel::catch_with("recognizer panicked", || {
        backend.run_recognizer(orientation, batch, frames, x)
    })
    .unwrap_or_else(Err)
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

/// Backend construction options derived once from [`OronoConfig`].
///
/// Grouping them keeps the three `Option<usize>` values from being passed as
/// interchangeable positional arguments.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct BackendOptions {
    pub(crate) intra_threads: Option<usize>,
    pub(crate) plan_cache_capacity: Option<usize>,
    pub(crate) detector_threads: Option<usize>,
}

impl From<&OronoConfig> for BackendOptions {
    fn from(config: &OronoConfig) -> Self {
        Self {
            intra_threads: config.intra_threads,
            plan_cache_capacity: config.plan_cache_capacity,
            detector_threads: config.detector_threads,
        }
    }
}

/// Builds the configured [`InferenceBackend`] from an already verified bundle.
///
/// Returns [`OronoError::UnsupportedRuntime`] when the requested runtime was not
/// compiled into this build, and [`OronoError::BackendInit`] when the model bytes
/// fail to parse, miss required inputs/outputs, or cannot be optimized.
pub(crate) fn create_backend(
    runtime: RuntimeKind,
    bundle: &ModelBundle,
    options: BackendOptions,
) -> Result<Box<dyn InferenceBackend>, OronoError> {
    // Every option is read by at least one feature-gated arm below; the
    // destructuring plus `let _` keeps all four feature combinations
    // warning-free.
    let BackendOptions {
        intra_threads,
        plan_cache_capacity,
        detector_threads,
    } = options;
    let _ = (bundle, intra_threads, plan_cache_capacity, detector_threads);
    // `RuntimeCapabilities` is the single source for runtime availability
    // (checked by `ensure_runtime_compiled` before models load). This match
    // only offers the constructors that exist in the current build: a runtime
    // whose Cargo feature is off yields `None` and falls through to one shared
    // error that takes its name from `runtime`, so no per-arm message can drift.
    let backend: Option<Result<Box<dyn InferenceBackend>, OronoError>> = match runtime {
        RuntimeKind::Tract => {
            #[cfg(feature = "tract")]
            {
                Some(
                    TractBackend::from_bundle_with_threads(
                        bundle,
                        plan_cache_capacity.unwrap_or(DEFAULT_PLAN_CACHE_CAPACITY),
                        detector_threads,
                    )
                    .map(|backend| Box::new(backend) as Box<dyn InferenceBackend>),
                )
            }
            #[cfg(not(feature = "tract"))]
            {
                None
            }
        }
        RuntimeKind::Ort => {
            #[cfg(feature = "ort")]
            {
                Some(
                    OrtBackend::from_bundle(bundle, intra_threads).map(|backend| {
                        Box::new(SerializedBackend::new(backend)) as Box<dyn InferenceBackend>
                    }),
                )
            }
            #[cfg(not(feature = "ort"))]
            {
                None
            }
        }
    };
    backend.unwrap_or_else(|| Err(OronoError::UnsupportedRuntime(runtime)))
}

/// Internal abstraction over ONNX inference runtimes (`tract`, `ort`, or test mocks).
///
/// Implementations are safe to call from several threads at once via `&self`;
/// a runtime that cannot provide that is wrapped in [`SerializedBackend`].
pub(crate) trait InferenceBackend: Send + Sync {
    /// Runs the Koume detector on a single 1024x1024 letterboxed image.
    ///
    /// - `x`: NCHW `float32` tensor of shape `[1, 3, 1024, 1024]`
    /// - `valid`: `bool` tensor of shape `[1, 1024, 1024]`
    ///
    /// Returns owned `text_logits` of shape `[1, 2, 1024, 1024]` flattened in
    /// row-major order.
    #[allow(dead_code)]
    fn run_detector(&self, x: &[f32], valid: &[bool]) -> Result<DetectorLogits, OronoError>;

    /// Runs the vertical or horizontal Kibinago recognizer on a batch of rectified line crops.
    ///
    /// - `orientation`: selects vertical (`[batch, 1, frames*16, 64]`) or horizontal
    ///   (`[batch, 1, 64, frames*16]`)
    /// - `batch`: batch size (`>= 1`)
    /// - `frames`: padded frame count (`length = frames * 16`)
    /// - `x`: flattened NCHW `float32` input tensor
    ///
    /// Returns owned [`RecognizerOutput`] whose `logits` have length
    /// `batch * time_steps * 8708`.
    #[allow(dead_code)]
    fn run_recognizer(
        &self,
        orientation: Orientation,
        batch: usize,
        frames: usize,
        x: &[f32],
    ) -> Result<RecognizerOutput, OronoError>;

    /// Whether independent pages may be processed concurrently on this backend.
    ///
    /// Defaults to `true`. Backends that serialize inference internally (for
    /// example `SerializedBackend`) override this to `false` so page workers do
    /// not queue behind the shared lock.
    fn supports_parallel_pages(&self) -> bool {
        true
    }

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
        &self,
        batches: Vec<RecognizerBatch>,
    ) -> Vec<Result<RecognizerOutput, OronoError>> {
        run_recognizer_batches_serial(batches, |request| {
            self.run_recognizer(
                request.orientation,
                request.batch,
                request.frames,
                &request.input,
            )
        })
    }
}

/// Runs recognizer requests serially in order, converting each request's panic
/// into [`OronoError::Inference`] without failing the other requests.
fn run_recognizer_batches_serial<F>(
    batches: Vec<RecognizerBatch>,
    mut run: F,
) -> Vec<Result<RecognizerOutput, OronoError>>
where
    F: FnMut(&RecognizerBatch) -> Result<RecognizerOutput, OronoError>,
{
    batches
        .into_iter()
        .map(|request| {
            // AssertUnwindSafe: a panicking backend only yields Err for this
            // request; callers treat the whole page as failed.
            crate::parallel::catch_worker(|| run(&request)).unwrap_or_else(Err)
        })
        .collect()
}

/// Exclusive inference surface for runtimes that cannot provide `&self` sharing.
///
/// `ort::Session::run` takes `&mut self` and the selected-output `RunOptions`
/// is not `Sync`, so the `ort` backend keeps its original `&mut self` shape and
/// is wrapped in [`SerializedBackend`] at construction time.
#[cfg(feature = "ort")]
pub(crate) trait ExclusiveInferenceBackend: Send {
    fn run_detector(&mut self, x: &[f32], valid: &[bool]) -> Result<DetectorLogits, OronoError>;

    fn run_recognizer(
        &mut self,
        orientation: Orientation,
        batch: usize,
        frames: usize,
        x: &[f32],
    ) -> Result<RecognizerOutput, OronoError>;

    fn recognizer_parallelism(&self) -> usize {
        1
    }

    fn run_recognizer_batches(
        &mut self,
        batches: Vec<RecognizerBatch>,
    ) -> Vec<Result<RecognizerOutput, OronoError>> {
        run_recognizer_batches_serial(batches, |request| {
            self.run_recognizer(
                request.orientation,
                request.batch,
                request.frames,
                &request.input,
            )
        })
    }
}

/// Serializes an [`ExclusiveInferenceBackend`] behind `&self`.
///
/// This keeps the `ort` runtime's behavior (one inference call at a time per
/// engine) while letting `OronoOcr` expose the shared API uniformly. The
/// adapter is generic over the exclusive backend so no extra trait object is
/// allocated.
#[cfg(feature = "ort")]
struct SerializedBackend<B: ExclusiveInferenceBackend> {
    inner: std::sync::Mutex<B>,
}

#[cfg(feature = "ort")]
impl<B: ExclusiveInferenceBackend> SerializedBackend<B> {
    fn new(inner: B) -> Self {
        Self {
            inner: std::sync::Mutex::new(inner),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, B> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(feature = "ort")]
impl<B: ExclusiveInferenceBackend + 'static> InferenceBackend for SerializedBackend<B> {
    fn run_detector(&self, x: &[f32], valid: &[bool]) -> Result<DetectorLogits, OronoError> {
        self.lock().run_detector(x, valid)
    }

    fn run_recognizer(
        &self,
        orientation: Orientation,
        batch: usize,
        frames: usize,
        x: &[f32],
    ) -> Result<RecognizerOutput, OronoError> {
        self.lock().run_recognizer(orientation, batch, frames, x)
    }

    fn supports_parallel_pages(&self) -> bool {
        false
    }

    fn recognizer_parallelism(&self) -> usize {
        self.lock().recognizer_parallelism()
    }

    fn run_recognizer_batches(
        &self,
        batches: Vec<RecognizerBatch>,
    ) -> Vec<Result<RecognizerOutput, OronoError>> {
        self.lock().run_recognizer_batches(batches)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_options_mirror_the_config_fields() {
        let config = OronoConfig::default()
            .with_plan_cache_capacity(Some(7))
            .with_detector_threads(Some(3));
        let options = BackendOptions::from(&config);
        assert_eq!(options.intra_threads, config.intra_threads);
        assert_eq!(options.plan_cache_capacity, Some(7));
        assert_eq!(options.detector_threads, Some(3));
        let default = BackendOptions::default();
        assert!(
            default.intra_threads.is_none()
                && default.plan_cache_capacity.is_none()
                && default.detector_threads.is_none()
        );
    }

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

    #[test]
    fn validate_recognizer_input_enforces_one_contract() {
        let per_frame = KIBINAGO_FRAME_WIDTH * KIBINAGO_SHORT_SIDE;
        assert_eq!(
            validate_recognizer_input(2, 3, 2 * 3 * per_frame).unwrap(),
            3 * KIBINAGO_FRAME_WIDTH
        );
        for (batch, frames, len) in [
            (0, 1, 0),
            (1, 0, 0),
            (1, 1, 0),
            (1, 1, per_frame - 1),
            (1, 1, per_frame + 1),
            (2, 3, 3 * per_frame),
            (usize::MAX, 2, 0),
            (1, usize::MAX, 0),
            (usize::MAX, usize::MAX, 0),
        ] {
            assert!(
                matches!(
                    validate_recognizer_input(batch, frames, len),
                    Err(OronoError::Inference(_))
                ),
                "batch={batch} frames={frames} len={len}"
            );
        }
    }

    struct PanickingDetector;

    impl InferenceBackend for PanickingDetector {
        fn run_detector(&self, _x: &[f32], _valid: &[bool]) -> Result<DetectorLogits, OronoError> {
            panic!("mock detector crash");
        }

        fn run_recognizer(
            &self,
            _orientation: Orientation,
            _batch: usize,
            _frames: usize,
            _x: &[f32],
        ) -> Result<RecognizerOutput, OronoError> {
            panic!("mock recognizer crash");
        }
    }

    #[test]
    fn detector_panic_becomes_err_with_payload() {
        let err = run_detector_guarded(&PanickingDetector, &[], &[]).unwrap_err();
        assert!(matches!(
            err,
            OronoError::Inference(ref m) if m == "detector panicked: mock detector crash"
        ));
    }

    #[test]
    fn default_backend_supports_parallel_pages() {
        assert!(PanickingDetector.supports_parallel_pages());
    }

    #[cfg(feature = "ort")]
    struct NoopExclusiveBackend;

    #[cfg(feature = "ort")]
    impl ExclusiveInferenceBackend for NoopExclusiveBackend {
        fn run_detector(
            &mut self,
            _x: &[f32],
            _valid: &[bool],
        ) -> Result<DetectorLogits, OronoError> {
            Ok(Vec::new().into())
        }

        fn run_recognizer(
            &mut self,
            _orientation: Orientation,
            _batch: usize,
            frames: usize,
            _x: &[f32],
        ) -> Result<RecognizerOutput, OronoError> {
            Ok((frames, Vec::new()).into())
        }
    }

    #[cfg(feature = "ort")]
    #[test]
    fn serialized_backend_does_not_support_parallel_pages() {
        let serialized = SerializedBackend::new(NoopExclusiveBackend);
        assert!(!serialized.supports_parallel_pages());
    }

    #[test]
    fn default_batch_runner_keeps_recognizer_panic_payload() {
        let request = RecognizerBatch {
            orientation: Orientation::Horizontal,
            batch: 1,
            frames: 1,
            input: Vec::new(),
        };
        let results = PanickingDetector.run_recognizer_batches(vec![request]);
        assert!(matches!(
            results[0],
            Err(OronoError::Inference(ref m)) if m == "parallel worker panicked: mock recognizer crash"
        ));
    }

    #[test]
    fn serial_batch_runner_preserves_order_and_isolates_panic() {
        let requests = vec![
            RecognizerBatch {
                orientation: Orientation::Horizontal,
                batch: 1,
                frames: 1,
                input: vec![1.0],
            },
            RecognizerBatch {
                orientation: Orientation::Vertical,
                batch: 1,
                frames: 2,
                input: vec![2.0],
            },
            RecognizerBatch {
                orientation: Orientation::Horizontal,
                batch: 2,
                frames: 3,
                input: vec![3.0],
            },
        ];
        let results = run_recognizer_batches_serial(requests, |request| {
            if request.input == [2.0] {
                panic!("simulated batch panic");
            }
            Ok((request.frames, request.input.clone()).into())
        });
        assert_eq!(results.len(), 3);
        assert_eq!(
            results[0].as_ref().unwrap(),
            &RecognizerOutput {
                steps: 1,
                logits: vec![1.0].into(),
            }
        );
        assert!(matches!(
            results[1],
            Err(OronoError::Inference(ref message))
                if message == "parallel worker panicked: simulated batch panic"
        ));
        assert_eq!(
            results[2].as_ref().unwrap(),
            &RecognizerOutput {
                steps: 3,
                logits: vec![3.0].into(),
            }
        );
    }

    #[cfg(any(feature = "tract", feature = "ort"))]
    #[test]
    fn model_io_contract_names_are_single_source() {
        assert_eq!(DETECTOR_OUTPUT, "text_logits");
        assert_eq!(
            DETECTOR_OUTPUTS,
            ["lem", "page_tokens", "text_logits", "image_logits"]
        );
        assert_eq!(RECOGNIZER_OUTPUT, "logits");
        #[cfg(feature = "ort")]
        {
            assert_eq!(DETECTOR_INPUT_X, "x");
            assert_eq!(DETECTOR_INPUT_VALID, "valid");
            assert_eq!(RECOGNIZER_INPUT, "x");
        }
    }

    #[cfg(any(feature = "tract", feature = "ort"))]
    #[test]
    fn shared_backend_shapes_and_error_wording_are_single_source() {
        assert_eq!(
            detector_input_shape(),
            [1, 3, KOUME_INPUT_SIZE, KOUME_INPUT_SIZE]
        );
        assert_eq!(
            detector_valid_shape(),
            [1, KOUME_INPUT_SIZE, KOUME_INPUT_SIZE]
        );

        let input = tensor_error("koume input", "boom");
        assert!(matches!(input, OronoError::Inference(ref m) if m == "invalid koume input: boom"));
        let inference = inference_error("kibinago", "boom");
        assert!(
            matches!(inference, OronoError::Inference(ref m) if m == "kibinago inference failed: boom")
        );
    }

    #[cfg(any(feature = "tract", feature = "ort"))]
    #[test]
    fn validate_detector_inputs_enforces_boundaries_and_messages() {
        let expected_x = 3 * KOUME_INPUT_SIZE * KOUME_INPUT_SIZE;
        let expected_valid = KOUME_INPUT_SIZE * KOUME_INPUT_SIZE;
        assert!(validate_detector_inputs(expected_x, expected_valid).is_ok());

        for (x_len, valid_len, expected_message) in [
            (
                expected_x - 1,
                expected_valid,
                format!(
                    "unexpected koume input length: expected {expected_x}, got {}",
                    expected_x - 1
                ),
            ),
            (
                expected_x + 1,
                expected_valid,
                format!(
                    "unexpected koume input length: expected {expected_x}, got {}",
                    expected_x + 1
                ),
            ),
            (
                usize::MAX,
                expected_valid,
                format!(
                    "unexpected koume input length: expected {expected_x}, got {}",
                    usize::MAX
                ),
            ),
            (
                expected_x,
                expected_valid - 1,
                format!(
                    "unexpected koume valid-mask length: expected {expected_valid}, got {}",
                    expected_valid - 1
                ),
            ),
            (
                expected_x,
                expected_valid + 1,
                format!(
                    "unexpected koume valid-mask length: expected {expected_valid}, got {}",
                    expected_valid + 1
                ),
            ),
            (
                expected_x,
                usize::MAX,
                format!(
                    "unexpected koume valid-mask length: expected {expected_valid}, got {}",
                    usize::MAX
                ),
            ),
        ] {
            match validate_detector_inputs(x_len, valid_len) {
                Err(OronoError::Inference(message)) => {
                    assert_eq!(message, expected_message);
                }
                other => panic!("expected Inference error, got {other:?}"),
            }
        }
    }

    #[cfg(any(feature = "tract", feature = "ort"))]
    #[test]
    fn recognizer_shape4_selects_vertical_and_horizontal_layouts() {
        assert_eq!(
            recognizer_shape4(Orientation::Vertical, 2, 96),
            [2, 1, 96, KIBINAGO_SHORT_SIDE]
        );
        assert_eq!(
            recognizer_shape4(Orientation::Horizontal, 2, 96),
            [2, 1, KIBINAGO_SHORT_SIDE, 96]
        );
    }

    #[cfg(any(feature = "tract", feature = "ort"))]
    #[test]
    fn extract_detector_logits_validates_shape_and_data_length() {
        let len = 2 * KOUME_INPUT_SIZE * KOUME_INPUT_SIZE;
        let mut data = vec![0.25f32; len];
        data[0] = 1.25;
        data[len - 1] = -2.5;
        let shape = [1, 2, KOUME_INPUT_SIZE, KOUME_INPUT_SIZE];
        let extracted = extract_detector_logits(&shape, &data).unwrap();
        assert_eq!(extracted.as_slice(), data.as_slice());

        let err = extract_detector_logits(&[1, 1, KOUME_INPUT_SIZE, KOUME_INPUT_SIZE], &data)
            .unwrap_err();
        assert!(matches!(
            err,
            OronoError::Inference(ref message)
                if message
                    == "unexpected koume text_logits shape: expected [1, 2, 1024, 1024], got [1, 1, 1024, 1024]"
        ));

        for (wrong_len, actual) in [(len - 1, len - 1), (len + 1, len + 1)] {
            let wrong_data = vec![0.25f32; wrong_len];
            let err = extract_detector_logits(&shape, &wrong_data).unwrap_err();
            assert!(matches!(
                err,
                OronoError::Inference(ref message)
                    if message
                        == &format!(
                            "unexpected koume text_logits data length: expected {len}, got {actual}"
                        )
            ));
        }
    }

    #[cfg(any(feature = "tract", feature = "ort"))]
    #[test]
    fn extract_recognizer_logits_validates_shape_and_data_length() {
        let batch = 2;
        let length = 128;
        let steps = 8;
        let len = batch * steps * VOCAB_SIZE;
        let mut data: Vec<f32> = (0..len).map(|index| (index % 11) as f32 * 0.5).collect();
        data[len - 1] = -3.0;
        let shape = [batch, steps, VOCAB_SIZE];
        let extracted = extract_recognizer_logits(&shape, &data, batch, length).unwrap();
        assert_eq!(extracted.steps, steps);
        assert_eq!(extracted.logits.as_slice(), data.as_slice());

        for bad_shape in [
            vec![batch, steps, VOCAB_SIZE - 1],
            vec![batch, steps - 1, VOCAB_SIZE],
            vec![1, steps, VOCAB_SIZE],
            vec![batch, steps],
        ] {
            let err = extract_recognizer_logits(&bad_shape, &data, batch, length).unwrap_err();
            assert!(matches!(
                err,
                OronoError::Inference(ref message)
                    if message
                        == &format!(
                            "unexpected kibinago logits shape: expected [2, 8, 8708], got {bad_shape:?}"
                        )
            ));
        }

        for wrong_len in [len - 1, len + 1] {
            let wrong_data = vec![0.25f32; wrong_len];
            let err = extract_recognizer_logits(&shape, &wrong_data, batch, length).unwrap_err();
            assert!(matches!(
                err,
                OronoError::Inference(ref message)
                    if message
                        == &format!(
                            "unexpected kibinago logits data length: expected {len}, got {wrong_len}"
                        )
            ));
        }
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

    /// Minimal valid vocabulary plus garbage model bytes: enough to call
    /// `create_backend`, which never reads the bundle for an uncompiled runtime.
    #[cfg(any(not(feature = "tract"), not(feature = "ort")))]
    fn garbage_bundle() -> ModelBundle<'static> {
        let mut entries = vec![String::new(), "あ".to_string()];
        entries.extend((2..VOCAB_SIZE).map(|index| format!("v{index}")));
        let json = serde_json::to_vec(&entries).unwrap();
        ModelBundle {
            detector_onnx: b"not-an-onnx-model".to_vec().into(),
            recognizer_vertical_onnx: b"not-an-onnx-model".to_vec().into(),
            recognizer_horizontal_onnx: b"not-an-onnx-model".to_vec().into(),
            vocab: crate::vocab::Vocab::from_json_bytes(&json).unwrap(),
        }
    }

    /// A runtime whose Cargo feature is off is rejected by the one fallback that
    /// names the requested runtime, without relying on per-arm duplicate errors.
    #[cfg(any(not(feature = "tract"), not(feature = "ort")))]
    #[test]
    fn create_backend_reports_uncompiled_runtime_with_one_error() {
        let bundle = garbage_bundle();
        for runtime in [RuntimeKind::Tract, RuntimeKind::Ort] {
            if runtime.capabilities().compiled {
                continue;
            }
            match create_backend(runtime, &bundle, BackendOptions::default()) {
                Ok(_) => panic!("{runtime:?} must not build without its feature"),
                Err(err) => assert!(
                    matches!(&err, OronoError::UnsupportedRuntime(requested) if *requested == runtime),
                    "{runtime:?}: {err:?}"
                ),
            }
        }
    }
}
