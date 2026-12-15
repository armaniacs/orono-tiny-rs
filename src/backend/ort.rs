//! Native ONNX Runtime inference backend behind `feature = "ort"`.
//!
//! The `ort` dependency is declared with `default-features = false`, so a plain
//! `cargo check --features ort` never downloads C++ binaries; the shared library
//! is resolved at runtime from `ORT_DYLIB_PATH` (or the process default) when a
//! backend is actually constructed.

use std::sync::Mutex;

use ort::environment::Environment;
use ort::session::{HasSelectedOutputs, OutputSelector, RunOptions, Session};
use ort::value::Tensor;

use crate::backend::{
    require_output_names, validate_kibinago_logits_shape, validate_koume_text_logits_shape,
    validate_recognizer_input, ExclusiveInferenceBackend, KIBINAGO_SHORT_SIDE, KOUME_INPUT_SIZE,
};
use crate::error::OronoError;
use crate::loader::ModelBundle;
use crate::types::Orientation;

/// Koume detector input tensor names.
const DETECTOR_INPUT_X: &str = "x";
const DETECTOR_INPUT_VALID: &str = "valid";
/// Koume detector output kept for the OCR pipeline.
const DETECTOR_OUTPUT: &str = "text_logits";
/// Canonical Koume outputs; all four must exist so swapped model bytes fail fast.
const DETECTOR_OUTPUTS: [&str; 4] = ["lem", "page_tokens", "text_logits", "image_logits"];
/// Kibinago recognizer input/output tensor names.
const RECOGNIZER_INPUT: &str = "x";
const RECOGNIZER_OUTPUT: &str = "logits";

/// Native ONNX Runtime inference backend selected with `RuntimeKind::Ort`.
pub(crate) struct OrtBackend {
    _environment: Environment,
    detector: Session,
    /// Run options requesting only `text_logits` so the unused `lem`,
    /// `page_tokens`, and `image_logits` heads are pruned from evaluation.
    detector_options: RunOptions<HasSelectedOutputs>,
    recognizer_vertical: Session,
    recognizer_horizontal: Session,
}

impl OrtBackend {
    /// Loads all three models from memory and validates their I/O contracts.
    ///
    /// Never panics: every failure mode — including a missing `ORT_DYLIB_PATH`
    /// (where `ort`'s `load-dynamic` loader would otherwise panic) and an
    /// incompatible dylib — is reported as [`OronoError::BackendInit`].
    /// The dylib must be pointed at explicitly via `ORT_DYLIB_PATH`; the
    /// ambient library search path is deliberately not probed so a missing
    /// runtime fails with a clear message instead of a `dlopen` panic.
    pub(crate) fn from_bundle(
        bundle: &ModelBundle,
        intra_threads: Option<usize>,
    ) -> Result<Self, OronoError> {
        // AssertUnwindSafe is safe here because build_inner only constructs ORT
        // sessions and validates output names; it does not hold mutable references
        // to external state that could be left inconsistent by an unwind.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            Self::build_inner(bundle, intra_threads)
        }));
        match outcome {
            Ok(result) => result,
            Err(_) => Err(OronoError::BackendInit(
                "ORT backend panicked during initialization; check that ORT_DYLIB_PATH \
                 points at a compatible libonnxruntime shared library"
                    .to_string(),
            )),
        }
    }

    /// Loads all three models from memory and validates their I/O contracts.
    fn build_inner(bundle: &ModelBundle, intra_threads: Option<usize>) -> Result<Self, OronoError> {
        let environment = ENVIRONMENT.get_or_init(load_environment)?;

        let detector_options = RunOptions::new()
            .map_err(|err| {
                OronoError::BackendInit(format!("failed to create ORT run options: {err:?}"))
            })?
            .with_outputs(OutputSelector::no_default().with(DETECTOR_OUTPUT));

        let detector = build_session(&environment, &bundle.detector_onnx, "koume", intra_threads)?;
        let recognizer_vertical = build_session(
            &environment,
            &bundle.recognizer_vertical_onnx,
            "kibinago_v",
            intra_threads,
        )?;
        let recognizer_horizontal = build_session(
            &environment,
            &bundle.recognizer_horizontal_onnx,
            "kibinago_h",
            intra_threads,
        )?;

        let backend = Self {
            _environment: environment,
            detector,
            detector_options,
            recognizer_vertical,
            recognizer_horizontal,
        };

        require_output_names(
            "koume",
            &session_output_names(&backend.detector),
            &DETECTOR_OUTPUTS,
        )?;
        require_output_names(
            "kibinago_v",
            &session_output_names(&backend.recognizer_vertical),
            &[RECOGNIZER_OUTPUT],
        )?;
        require_output_names(
            "kibinago_h",
            &session_output_names(&backend.recognizer_horizontal),
            &[RECOGNIZER_OUTPUT],
        )?;
        Ok(backend)
    }
}

impl ExclusiveInferenceBackend for OrtBackend {
    fn run_detector(&mut self, x: &[f32], valid: &[bool]) -> Result<Vec<f32>, OronoError> {
        let size = KOUME_INPUT_SIZE;
        if x.len() != 3 * size * size {
            return Err(OronoError::Inference(format!(
                "unexpected koume input length: expected {}, got {}",
                3 * size * size,
                x.len()
            )));
        }
        if valid.len() != size * size {
            return Err(OronoError::Inference(format!(
                "unexpected koume valid-mask length: expected {}, got {}",
                size * size,
                valid.len()
            )));
        }
        let x_value = Tensor::from_array(([1usize, 3, size, size], x.to_vec()))
            .map_err(|err| OronoError::Inference(format!("invalid koume input: {err:?}")))?;
        let valid_value = Tensor::from_array(([1usize, size, size], valid.to_vec()))
            .map_err(|err| OronoError::Inference(format!("invalid koume mask: {err:?}")))?;
        let outputs = self
            .detector
            .run_with_options(
                ort::inputs![DETECTOR_INPUT_X => &x_value, DETECTOR_INPUT_VALID => &valid_value],
                &self.detector_options,
            )
            .map_err(|err| OronoError::Inference(format!("koume inference failed: {err:?}")))?;
        let (shape, data) = outputs[DETECTOR_OUTPUT]
            .try_extract_tensor::<f32>()
            .map_err(|err| OronoError::Inference(format!("invalid koume output: {err:?}")))?;
        let shape: Vec<usize> = shape.iter().map(|&dimension| dimension as usize).collect();
        validate_koume_text_logits_shape(&shape)?;
        Ok(data.to_vec())
    }

    fn run_recognizer(
        &mut self,
        orientation: Orientation,
        batch: usize,
        frames: usize,
        x: &[f32],
    ) -> Result<(usize, Vec<f32>), OronoError> {
        let vertical = orientation == Orientation::Vertical;
        let length = validate_recognizer_input(batch, frames, x.len())?;
        let x_value = if vertical {
            Tensor::from_array(([batch, 1, length, KIBINAGO_SHORT_SIDE], x.to_vec()))
        } else {
            Tensor::from_array(([batch, 1, KIBINAGO_SHORT_SIDE, length], x.to_vec()))
        }
        .map_err(|err| OronoError::Inference(format!("invalid recognizer input: {err:?}")))?;
        let session = if vertical {
            &mut self.recognizer_vertical
        } else {
            &mut self.recognizer_horizontal
        };
        let outputs = session
            .run(ort::inputs![RECOGNIZER_INPUT => &x_value])
            .map_err(|err| OronoError::Inference(format!("kibinago inference failed: {err:?}")))?;
        let (shape, data) = outputs[RECOGNIZER_OUTPUT]
            .try_extract_tensor::<f32>()
            .map_err(|err| OronoError::Inference(format!("invalid recognizer output: {err:?}")))?;
        let shape: Vec<usize> = shape.iter().map(|&dimension| dimension as usize).collect();
        let steps = validate_kibinago_logits_shape(&shape, batch, length)?;
        Ok((steps, data.to_vec()))
    }
}

/// Process-wide ORT environment shared by every backend.
///
/// `ort` allows exactly one environment per process: `EnvironmentBuilder::build`
/// fails once a first one was created, even after that one was dropped. The
/// environment is therefore built once and cloned (it is `Arc`-backed) for each
/// backend. Consequently `ORT_DYLIB_PATH` is read only by the first successful
/// construction; later changes to it are ignored for the process lifetime.
static ENVIRONMENT: SharedInit<Environment> = SharedInit::new();

/// Lazily initialized, clone-shared value. Failed initializations are not
/// cached, so a later call may retry (e.g. after `ORT_DYLIB_PATH` is fixed).
struct SharedInit<T> {
    slot: Mutex<Option<T>>,
}

impl<T: Clone> SharedInit<T> {
    const fn new() -> Self {
        Self {
            slot: Mutex::new(None),
        }
    }

    /// The lock is held while `init` runs so concurrent callers never race to
    /// build a second environment.
    fn get_or_init(&self, init: impl FnOnce() -> Result<T, OronoError>) -> Result<T, OronoError> {
        // A panic inside `init` (caught by `from_bundle`) poisons the lock but
        // leaves the slot untouched, so recovering the guard is sound.
        let mut slot = self
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(value) = slot.as_ref() {
            return Ok(value.clone());
        }
        let value = init()?;
        *slot = Some(value.clone());
        Ok(value)
    }
}

/// Resolves the ONNX Runtime shared library without ever triggering `ort`'s
/// `load-dynamic` panic path: the dylib must exist at `ORT_DYLIB_PATH`.
fn load_environment() -> Result<Environment, OronoError> {
    let path = std::env::var("ORT_DYLIB_PATH").unwrap_or_default();
    if path.is_empty() {
        return Err(OronoError::BackendInit(
            "ORT backend requires ORT_DYLIB_PATH pointing at libonnxruntime \
             (e.g. ORT_DYLIB_PATH=/path/to/libonnxruntime.dylib)"
                .to_string(),
        ));
    }
    if !std::path::Path::new(&path).exists() {
        return Err(OronoError::BackendInit(format!(
            "ORT_DYLIB_PATH does not exist: {path}"
        )));
    }
    ort::init_from(path)
        .map_err(|err| OronoError::BackendInit(format!("failed to load ORT dylib: {err:?}")))?
        .build()
        .map_err(|err| {
            OronoError::BackendInit(format!("failed to initialize ORT environment: {err:?}"))
        })
}

/// Builds one ORT session from in-memory model bytes.
fn build_session(
    environment: &Environment,
    model_bytes: &[u8],
    tag: &str,
    intra_threads: Option<usize>,
) -> Result<Session, OronoError> {
    let mut builder = Session::builder(environment).map_err(|err| {
        OronoError::BackendInit(format!("{tag}: failed to create session builder: {err:?}"))
    })?;
    if let Some(threads) = intra_threads {
        builder = builder.with_intra_threads(threads).map_err(|err| {
            OronoError::BackendInit(format!("{tag}: failed to set intra_threads: {err:?}"))
        })?;
    }
    builder.commit_from_memory(model_bytes).map_err(|err| {
        OronoError::BackendInit(format!("{tag}: failed to load model from memory: {err:?}"))
    })
}

/// Lists session output names for contract validation.
fn session_output_names(session: &Session) -> Vec<String> {
    session
        .outputs()
        .iter()
        .map(|output| output.name().to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::VOCAB_SIZE;
    use crate::vocab::Vocab;

    fn fixture_vocab() -> Vocab {
        let mut entries = vec![String::new(), "あ".to_string()];
        entries.extend((2..VOCAB_SIZE).map(|index| format!("v{index}")));
        let json = serde_json::to_vec(&entries).expect("fixture vocab must serialize");
        Vocab::from_json_bytes(&json).expect("fixture vocab must parse")
    }

    #[cfg(feature = "tract")]
    #[test]
    #[ignore = "requires ORT_DYLIB_PATH and local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn real_models_agree_with_tract_backend() {
        use crate::backend::InferenceBackend;
        use crate::backend::{TractBackend, VOCAB_SIZE};
        use crate::backend::{KIBINAGO_FRAME_WIDTH, KIBINAGO_SHORT_SIDE, KOUME_INPUT_SIZE};
        use crate::types::Orientation;

        if std::env::var("ORT_DYLIB_PATH")
            .unwrap_or_default()
            .is_empty()
        {
            eprintln!("skipping: ORT_DYLIB_PATH is not set");
            return;
        }
        let dir = std::env::var("ORONO_MODELS_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from("orono-tiny-models"));
        assert!(dir.exists(), "models dir not found: {}", dir.display());

        let bundle =
            ModelBundle::from_dir(&dir, true).expect("verified bundle must load from models dir");
        let mut ort = OrtBackend::from_bundle(&bundle, Some(2)).expect("ORT backend must build");
        let mut tract = TractBackend::from_bundle(&bundle, crate::backend::MAX_PLAN_CACHE_ENTRIES)
            .expect("tract backend must build");

        // Koume detector agreement on identical input.
        let size = KOUME_INPUT_SIZE;
        let x = vec![0.0f32; 3 * size * size];
        let valid = vec![true; size * size];
        let ort_logits = ort
            .run_detector(&x, &valid)
            .expect("ORT koume run must succeed");
        let tract_logits = tract
            .run_detector(&x, &valid)
            .expect("tract koume run must succeed");
        assert_eq!(ort_logits.len(), tract_logits.len());
        let diff: f32 = ort_logits
            .iter()
            .zip(tract_logits.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        let matches = ort_logits
            .iter()
            .zip(tract_logits.iter())
            .filter(|(&a, &b)| (a > 0.0) == (b > 0.0))
            .count();
        let mask = matches as f64 / ort_logits.len() as f64;
        println!("ort-vs-tract koume max_abs_diff={diff:.4} mask_match={mask:.6}");
        assert!(diff < 1.0, "koume backends diverge: {diff:.4}");
        assert!(mask >= 0.99, "koume mask agreement too low: {mask:.6}");

        // Kibinago recognizer agreement: identical decodes on identical inputs.
        for (orientation, seed) in [
            (Orientation::Vertical, 11u64),
            (Orientation::Horizontal, 77u64),
        ] {
            let frames = 8usize;
            let length = frames * KIBINAGO_FRAME_WIDTH;
            let input: Vec<f32> = {
                let mut state = seed | 1;
                (0..length * KIBINAGO_SHORT_SIDE)
                    .map(|_| {
                        state ^= state << 13;
                        state ^= state >> 7;
                        state ^= state << 17;
                        ((state >> 11) as f32) / (u64::MAX as f32) - 0.5
                    })
                    .collect()
            };
            let (ort_steps, ort_out) = ort
                .run_recognizer(orientation, 1, frames, &input)
                .expect("ORT kibinago run must succeed");
            let (tract_steps, tract_out) = tract
                .run_recognizer(orientation, 1, frames, &input)
                .expect("tract kibinago run must succeed");
            assert_eq!((ort_steps, tract_steps), (frames, frames));
            assert_eq!(ort_out.len(), tract_out.len());
            assert_eq!(ort_out.len(), frames * VOCAB_SIZE);
            let total_frames = ort_steps;
            let mut agree = 0usize;
            for t in 0..total_frames {
                let arg = |logits: &[f32]| {
                    logits[t * VOCAB_SIZE..(t + 1) * VOCAB_SIZE]
                        .iter()
                        .enumerate()
                        .max_by(|(_, a), (_, b)| a.total_cmp(b))
                        .map(|(index, _)| index)
                        .unwrap_or(0)
                };
                if arg(&ort_out) == arg(&tract_out) {
                    agree += 1;
                }
            }
            println!(
                "ort-vs-tract {orientation:?} frames={frames}: {agree}/{total_frames} frames agree"
            );
            assert_eq!(
                agree, total_frames,
                "every {orientation:?} frame must decode identically"
            );
        }
    }

    #[test]
    fn shared_init_runs_once_and_shares_value() {
        let cell: SharedInit<u32> = SharedInit::new();
        let mut calls = 0;
        assert_eq!(
            cell.get_or_init(|| {
                calls += 1;
                Ok(7)
            })
            .unwrap(),
            7
        );
        assert_eq!(
            cell.get_or_init(|| {
                calls += 1;
                Ok(9)
            })
            .unwrap(),
            7
        );
        assert_eq!(calls, 1);
    }

    #[test]
    fn shared_init_retries_after_failure() {
        let cell: SharedInit<u32> = SharedInit::new();
        let err = cell.get_or_init(|| Err(OronoError::BackendInit("boom".into())));
        assert!(matches!(err, Err(OronoError::BackendInit(_))));
        assert_eq!(cell.get_or_init(|| Ok(3)).unwrap(), 3);
    }

    #[test]
    fn shared_init_survives_panic_in_init() {
        let cell: SharedInit<u32> = SharedInit::new();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = cell.get_or_init(|| panic!("init panic"));
        }));
        assert!(panicked.is_err());
        assert_eq!(cell.get_or_init(|| Ok(5)).unwrap(), 5);
    }

    #[test]
    fn shared_init_concurrent_callers_init_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let cell: SharedInit<u32> = SharedInit::new();
        let calls = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let value = cell
                        .get_or_init(|| {
                            calls.fetch_add(1, Ordering::SeqCst);
                            Ok(1)
                        })
                        .unwrap();
                    assert_eq!(value, 1);
                });
            }
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn from_bundle_rejects_garbage_bytes() {
        let bundle = ModelBundle {
            detector_onnx: b"not-an-onnx-model".to_vec().into(),
            recognizer_vertical_onnx: b"not-an-onnx-model".to_vec().into(),
            recognizer_horizontal_onnx: b"not-an-onnx-model".to_vec().into(),
            vocab: fixture_vocab(),
        };
        let err = match OrtBackend::from_bundle(&bundle, None) {
            Ok(_) => panic!("garbage bytes must not build an ORT backend"),
            Err(err) => err,
        };
        assert!(matches!(err, OronoError::BackendInit(_)));
    }

    #[test]
    #[ignore = "requires ORT_DYLIB_PATH and local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn second_backend_and_recovery_after_malformed_model() {
        if std::env::var("ORT_DYLIB_PATH")
            .unwrap_or_default()
            .is_empty()
        {
            eprintln!("skipping: ORT_DYLIB_PATH is not set");
            return;
        }
        let dir = std::env::var("ORONO_MODELS_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from("orono-tiny-models"));
        let good = ModelBundle::from_dir(&dir, true).expect("verified bundle must load");
        let bad = ModelBundle {
            detector_onnx: b"not-an-onnx-model".to_vec().into(),
            recognizer_vertical_onnx: b"not-an-onnx-model".to_vec().into(),
            recognizer_horizontal_onnx: b"not-an-onnx-model".to_vec().into(),
            vocab: fixture_vocab(),
        };
        let _first = OrtBackend::from_bundle(&good, None).expect("first backend must build");
        let _second = OrtBackend::from_bundle(&good, None).expect("second backend must build");
        assert!(OrtBackend::from_bundle(&bad, None).is_err());
        OrtBackend::from_bundle(&good, None).expect("backend must build after a failure");
    }

    #[test]
    #[ignore = "requires ORT_DYLIB_PATH and local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn explicit_intra_threads_builds_and_runs_a_recognizer_batch() {
        if std::env::var("ORT_DYLIB_PATH")
            .unwrap_or_default()
            .is_empty()
        {
            eprintln!("skipping: ORT_DYLIB_PATH is not set");
            return;
        }
        let dir = std::env::var("ORONO_MODELS_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from("orono-tiny-models"));
        let bundle = ModelBundle::from_dir(&dir, true).expect("verified bundle must load");
        let frames = 8;
        let input =
            vec![0.0f32; frames * crate::backend::KIBINAGO_FRAME_WIDTH * KIBINAGO_SHORT_SIDE];
        let mut outputs = Vec::new();
        for threads in [None, Some(1), Some(2)] {
            let mut backend =
                OrtBackend::from_bundle(&bundle, threads).expect("backend must build");
            let (steps, logits) = backend
                .run_recognizer(Orientation::Horizontal, 1, frames, &input)
                .expect("recognizer must run");
            assert!(steps > 0, "threads={threads:?}");
            outputs.push((steps, logits));
        }
        // Thread count may change float summation order, so only the output
        // shape is required to match.
        assert!(outputs.windows(2).all(|pair| pair[0].0 == pair[1].0));
        assert!(outputs
            .windows(2)
            .all(|pair| pair[0].1.len() == pair[1].1.len()));
    }
}
