//! Independent pure-Rust OCR library for the [Orono Tiny](https://huggingface.co/Mori-kamiyama/orono-tiny)
//! Japanese vertical and horizontal text recognition models.
//!
//! This crate intentionally returns raw detected and recognized text lines without
//! imposing a reading-order algorithm, keeping model footprint under 30 MB and
//! allowing callers (such as `pdfukei`) to apply their own layout ordering.
//!
//! # Quick Start
//!
//! ```no_run
//! use orono_tiny::{OronoConfig, OronoOcr};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let image = image::open("page.png")?;
//! let mut ocr = OronoOcr::from_dir("./orono-tiny-models", OronoConfig::default())?;
//! ocr.warmup()?;
//!
//! for line in ocr.recognize(&image)? {
//!     println!("[{:?}] {}", line.orientation, line.text);
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # Configuration Defaults
//!
//! ```
//! use orono_tiny::{OronoConfig, RuntimeKind};
//!
//! let cfg = OronoConfig::default();
//! assert_eq!(cfg.runtime, RuntimeKind::Tract);
//! assert!(cfg.verify_sha256);
//! assert_eq!(cfg.max_batch_size, 32);
//! ```
//!
//! # Migrating from 0.1 to 0.2
//!
//! 0.2.0 is the only release with breaking changes in this series; later
//! additions to the types below are non-breaking.
//!
//! ## `OronoConfig` is `#[non_exhaustive]`
//!
//! Struct literals (including `..Default::default()`) no longer compile in
//! downstream crates. Use the `with_*` setters.
//!
//! ```
//! use orono_tiny::OronoConfig;
//!
//! // 0.1: OronoConfig { max_batch_size: 8, verify_sha256: false, ..OronoConfig::default() }
//! let cfg = OronoConfig::default()
//!     .with_max_batch_size(8)
//!     .with_verify_sha256(false);
//! assert!(cfg.validate().is_ok());
//! ```
//!
//! ## `OronoError` and `RuntimeKind` are `#[non_exhaustive]`
//!
//! `match` expressions need a wildcard arm.
//!
//! ```
//! use orono_tiny::{OronoError, RuntimeKind};
//!
//! fn describe(err: &OronoError) -> &'static str {
//!     match err {
//!         OronoError::MissingModelFile(_) => "missing model",
//!         OronoError::Io { .. } => "io",
//!         _ => "other",
//!     }
//! }
//!
//! fn runtime_name(kind: RuntimeKind) -> &'static str {
//!     match kind {
//!         RuntimeKind::Tract => "tract",
//!         RuntimeKind::Ort => "ort",
//!         _ => "unknown",
//!     }
//! }
//! # let _ = (describe, runtime_name);
//! ```
//!
//! ## `OronoError::Io` carries the operation and path
//!
//! `Io(std::io::Error)` became `Io { operation, path, source }`, and the
//! `From<std::io::Error> for OronoError` impl was removed. Patterns and
//! constructors must be rewritten; the underlying error is available through
//! `source` and `std::error::Error::source`.
//!
//! ```
//! use orono_tiny::OronoError;
//!
//! fn io_kind(err: &OronoError) -> Option<std::io::ErrorKind> {
//!     match err {
//!         // 0.1: OronoError::Io(e) => Some(e.kind()),
//!         OronoError::Io { source, .. } => Some(source.kind()),
//!         _ => None,
//!     }
//! }
//! # let _ = io_kind;
//! ```
//!
//! ## `intra_threads` with the `tract` runtime is rejected
//!
//! `OronoConfig::validate` (and therefore every constructor) now returns
//! [`OronoError::InvalidConfig`] for `intra_threads = Some(_)` combined with
//! `RuntimeKind::Tract`. In 0.1 the value was silently ignored. Remove the
//! setting, or select `RuntimeKind::Ort`.
//!
//! ## `Debug` output of `ModelBytes` is a summary
//!
//! `{:?}` on [`ModelBytes`] prints only byte lengths instead of the full
//! contents. Code that parsed the previous output must read the fields directly.

mod backend;
mod config;
mod detect;
#[cfg(feature = "download")]
mod download;
mod error;
mod loader;
mod manifest;
mod parallel;
mod recognize;
mod types;
mod vocab;

use std::fmt;
use std::path::Path;
#[cfg(feature = "download")]
use std::path::PathBuf;

use image::DynamicImage;

use crate::backend::{create_backend, InferenceBackend, WARMUP_FRAMES};
pub use crate::config::OronoConfig;
pub use crate::error::OronoError;
use crate::loader::ModelBundle;
pub use crate::types::{DetectedLine, ModelBytes, Orientation, RuntimeKind, TextLine};
use crate::vocab::Vocab;

/// Internal test-support helpers for offline loopback HTTP integration tests.
#[cfg(feature = "download")]
#[doc(hidden)]
pub mod __download_test_support {
    use std::path::Path;

    use crate::error::OronoError;

    pub fn ensure_assets_from_base_url(
        cache_dir: &Path,
        base_url: &str,
        assets: &[(&str, &str)],
    ) -> Result<(), OronoError> {
        crate::download::ensure_assets_from_base_url(cache_dir, base_url, assets)
    }

    pub fn ensure_assets_with_max_bytes(
        cache_dir: &Path,
        base_url: &str,
        assets: &[(&str, &str)],
        max_bytes: u64,
    ) -> Result<(), OronoError> {
        crate::download::ensure_assets_with_max_bytes(cache_dir, base_url, assets, max_bytes)
    }

    pub fn sha256_hex(bytes: &[u8]) -> String {
        crate::manifest::sha256_hex(bytes)
    }
}

/// Entry point for running Orono Tiny line detection and line recognition.
pub struct OronoOcr {
    #[allow(dead_code)]
    backend: Box<dyn InferenceBackend>,
    config: OronoConfig,
    #[allow(dead_code)]
    vocab: Option<Vocab>,
}

impl fmt::Debug for OronoOcr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OronoOcr")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl OronoOcr {
    /// Loads the four required Orono Tiny assets from a local directory.
    ///
    /// Validates `config` first, checks runtime availability, reads
    /// `koume_int8_light.onnx`, `kibinago_v_int8.onnx`, `kibinago_h_int8.onnx`, and
    /// `vocab.json` once into memory, optionally verifies their pinned SHA-256 digests,
    /// and validates the vocabulary contract.
    ///
    /// Each file must be a regular file (symlinks are followed to their target) no larger
    /// than its per-file limit. Violations return [`OronoError::Io`] before the content is
    /// read, so oversized files and FIFOs fail without exhausting memory or blocking.
    pub fn from_dir(dir: impl AsRef<Path>, config: OronoConfig) -> Result<Self, OronoError> {
        config.validate()?;
        Self::ensure_runtime_compiled(config.runtime)?;
        let loaded = ModelBundle::from_dir(dir.as_ref(), config.verify_sha256)?;
        Self::from_loaded_bundle(loaded, config)
    }

    /// Initializes the OCR engine directly from in-memory model and vocabulary bytes.
    pub fn from_bytes(bundle: ModelBytes<'_>, config: OronoConfig) -> Result<Self, OronoError> {
        config.validate()?;
        Self::ensure_runtime_compiled(config.runtime)?;
        let loaded = ModelBundle::from_bytes(bundle, config.verify_sha256)?;
        Self::from_loaded_bundle(loaded, config)
    }

    /// Downloads (on first run) and caches the pinned Orono Tiny assets from Hugging Face,
    /// verifies SHA-256 digests, and initializes the OCR engine.
    ///
    /// Cache directory resolution order:
    /// 1. Explicit `cache_dir` argument (`Some(dir)`)
    /// 2. `ORONO_CACHE_DIR` environment variable (when set and non-empty)
    /// 3. Platform standard cache directory (`<os_cache>/orono-tiny/<revision>`)
    #[cfg(feature = "download")]
    pub fn from_pretrained(
        cache_dir: Option<PathBuf>,
        config: OronoConfig,
    ) -> Result<Self, OronoError> {
        config.validate()?;
        Self::ensure_runtime_compiled(config.runtime)?;
        let dir = download::resolve_cache_dir(cache_dir);
        // Hash and read each cached file in a single pass; the downloader's own pre-check
        // would read and hash every file a second time.
        let loaded = match ModelBundle::from_dir(&dir, true) {
            Ok(loaded) => loaded,
            Err(_) => {
                download::ensure_official_models(Some(dir.clone()))?;
                ModelBundle::from_dir(&dir, true)?
            }
        };
        Self::from_loaded_bundle(loaded, config)
    }

    /// Internal constructor for injecting an [`InferenceBackend`] implementation or test mock.
    #[allow(dead_code)]
    pub(crate) fn from_backend(
        backend: Box<dyn InferenceBackend>,
        config: OronoConfig,
    ) -> Result<Self, OronoError> {
        config.validate()?;
        Ok(Self {
            backend,
            config,
            vocab: None,
        })
    }

    /// Attaches the CTC vocabulary used by [`OronoOcr::recognize_detected`].
    #[allow(dead_code)]
    pub(crate) fn with_vocab(mut self, vocab: Vocab) -> Self {
        self.vocab = Some(vocab);
        self
    }

    fn from_loaded_bundle(
        bundle: ModelBundle<'_>,
        config: OronoConfig,
    ) -> Result<Self, OronoError> {
        let backend = create_backend(
            config.runtime,
            &bundle,
            config.intra_threads,
            config.plan_cache_capacity,
            config.detector_threads,
        )?;
        Ok(Self {
            backend,
            config,
            vocab: Some(bundle.vocab),
        })
    }

    /// Returns the active engine configuration.
    pub fn config(&self) -> &OronoConfig {
        &self.config
    }

    /// Warms up the detector and representative recognizer shapes.
    ///
    /// Runs the detector once on a blank page and each recognizer orientation on
    /// small and large frame buckets so the first real [`OronoOcr::recognize`]
    /// call does not pay model-optimization latency. With the `tract` runtime
    /// and a non-zero [`OronoConfig::plan_cache_capacity`], it also builds the
    /// fixed-shape plans for those buckets.
    pub fn warmup(&mut self) -> Result<(), OronoError> {
        use crate::backend::{KIBINAGO_FRAME_WIDTH, KIBINAGO_SHORT_SIDE, KOUME_INPUT_SIZE};

        let size = KOUME_INPUT_SIZE;
        let blank = vec![0.0f32; 3 * size * size];
        let valid = vec![true; size * size];
        crate::backend::run_detector_guarded(self.backend.as_mut(), &blank, &valid)?;

        for orientation in [Orientation::Vertical, Orientation::Horizontal] {
            for frames in WARMUP_FRAMES {
                let packed = vec![0.0f32; frames * KIBINAGO_FRAME_WIDTH * KIBINAGO_SHORT_SIDE];
                self.backend
                    .run_recognizer(orientation, 1, frames, &packed)?;
            }
        }
        Ok(())
    }

    /// Runs line detection followed by line recognition on `image`, returning raw lines.
    ///
    /// Output may depend on the batching configuration (`max_batch_size` and the
    /// internal worker count): lines in one batch share a padded input width, which
    /// can change the model input. Identical output across configurations is not
    /// guaranteed for the real models.
    pub fn recognize(&mut self, image: &DynamicImage) -> Result<Vec<TextLine>, OronoError> {
        let detected = self.detect(image)?;
        self.recognize_detected(image, &detected)
    }

    /// Runs Koume line detection only, returning raw line geometries and orientations.
    pub fn detect(&mut self, image: &DynamicImage) -> Result<Vec<DetectedLine>, OronoError> {
        detect::detect_lines(self.backend.as_mut(), image, &self.config)
    }

    /// Runs Kibinago line recognition on pre-detected lines.
    ///
    /// Output may depend on the batching configuration (`max_batch_size` and the
    /// internal worker count): lines in one batch share a padded input width, which
    /// can change the model input. Identical output across configurations is not
    /// guaranteed for the real models.
    ///
    /// Returns [`OronoError::InputTooLarge`] for images beyond the supported size
    /// (checked before any pixel conversion), then [`OronoError::Inference`] for
    /// degenerate quads, then [`OronoError::BudgetExceeded`] when the line list
    /// cannot fit the internal memory budget. An empty `lines` slice returns an
    /// empty vector without inspecting the image.
    pub fn recognize_detected(
        &mut self,
        image: &DynamicImage,
        lines: &[DetectedLine],
    ) -> Result<Vec<TextLine>, OronoError> {
        if lines.is_empty() {
            return Ok(Vec::new());
        }
        let vocab = self.vocab.as_ref().ok_or_else(|| {
            OronoError::Inference("recognition vocabulary is not loaded".to_string())
        })?;
        recognize::recognize_lines(self.backend.as_mut(), vocab, image, lines, &self.config)
    }

    fn ensure_runtime_compiled(runtime: RuntimeKind) -> Result<(), OronoError> {
        match runtime {
            RuntimeKind::Tract => {
                #[cfg(feature = "tract")]
                {
                    Ok(())
                }
                #[cfg(not(feature = "tract"))]
                {
                    Err(OronoError::UnsupportedRuntime(RuntimeKind::Tract))
                }
            }
            RuntimeKind::Ort => {
                #[cfg(feature = "ort")]
                {
                    Ok(())
                }
                #[cfg(not(feature = "ort"))]
                {
                    Err(OronoError::UnsupportedRuntime(RuntimeKind::Ort))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::VOCAB_SIZE;
    use crate::vocab::Vocab;

    struct MockBackend {
        fail_detector: bool,
    }

    impl InferenceBackend for MockBackend {
        fn run_detector(&mut self, _x: &[f32], _valid: &[bool]) -> Result<Vec<f32>, OronoError> {
            if self.fail_detector {
                return Err(OronoError::Inference("simulated failure".to_string()));
            }
            Ok(vec![0.0; 2 * 1024 * 1024])
        }

        fn run_recognizer(
            &mut self,
            _orientation: Orientation,
            batch: usize,
            frames: usize,
            _x: &[f32],
        ) -> Result<(usize, Vec<f32>), OronoError> {
            Ok((frames, vec![0.0; batch * frames * 8708]))
        }
    }

    #[test]
    fn from_backend_validates_config_and_exposes_accessor() {
        let bad = OronoConfig {
            max_batch_size: 0,
            ..OronoConfig::default()
        };
        let err = OronoOcr::from_backend(
            Box::new(MockBackend {
                fail_detector: false,
            }),
            bad,
        )
        .unwrap_err();
        assert!(matches!(err, OronoError::InvalidConfig(_)));

        let mut engine = OronoOcr::from_backend(
            Box::new(MockBackend {
                fail_detector: false,
            }),
            OronoConfig::default(),
        )
        .expect("valid config must construct");
        assert_eq!(engine.config().max_batch_size, 32);
        assert!(format!("{engine:?}").contains("OronoOcr"));
        assert!(engine.warmup().is_ok());

        let blank = DynamicImage::new_rgb8(8, 8);
        let empty = engine
            .recognize_detected(&blank, &[])
            .expect("empty line slice must short-circuit");
        assert!(empty.is_empty());
    }

    #[test]
    fn mock_backend_trait_error_propagation_works() {
        let mut backend = MockBackend {
            fail_detector: true,
        };
        let err = backend.run_detector(&[], &[]).unwrap_err();
        assert!(matches!(err, OronoError::Inference(_)));
        assert!(err.to_string().contains("simulated failure"));
    }

    #[test]
    fn mock_end_to_end_recognize_returns_decoded_lines_with_geometry() {
        /// Backend with a painted horizontal detection and a scripted CTC peak.
        struct PipelineBackend {
            detector_logits: Vec<f32>,
        }

        impl PipelineBackend {
            fn with_horizontal_bar() -> Self {
                const SIZE: usize = 1024;
                let mut logits = vec![-5.0f32; 2 * SIZE * SIZE];
                for y in 600..=620 {
                    for x in 300..=700 {
                        logits[y * SIZE + x] = 5.0;
                        logits[SIZE * SIZE + y * SIZE + x] = 5.0;
                    }
                }
                Self {
                    detector_logits: logits,
                }
            }
        }

        impl InferenceBackend for PipelineBackend {
            fn run_detector(
                &mut self,
                _x: &[f32],
                _valid: &[bool],
            ) -> Result<Vec<f32>, OronoError> {
                Ok(self.detector_logits.clone())
            }

            fn run_recognizer(
                &mut self,
                _orientation: Orientation,
                batch: usize,
                frames: usize,
                _x: &[f32],
            ) -> Result<(usize, Vec<f32>), OronoError> {
                // Frame 0 peaks at token 1 ("あ"); every other frame is blank.
                let mut logits = vec![-1.0f32; batch * frames * VOCAB_SIZE];
                for item in 0..batch {
                    let base = item * frames * VOCAB_SIZE;
                    logits[base] = -1.0;
                    logits[base + 1] = 10.0;
                }
                Ok((frames, logits))
            }
        }

        fn fixture_vocab() -> Vocab {
            let mut entries = vec![String::new(), "あ".to_string()];
            entries.extend((2..VOCAB_SIZE).map(|index| format!("v{index}")));
            let json = serde_json::to_vec(&entries).expect("fixture vocab must serialize");
            Vocab::from_json_bytes(&json).expect("fixture vocab must parse")
        }

        let config = OronoConfig::default();
        let mut engine =
            OronoOcr::from_backend(Box::new(PipelineBackend::with_horizontal_bar()), config)
                .expect("valid config must construct")
                .with_vocab(fixture_vocab());
        assert!(engine.warmup().is_ok());

        let lines = engine
            .recognize(&DynamicImage::new_rgb8(1024, 1024))
            .expect("mock pipeline must run end to end");
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert_eq!(line.text, "あ");
        assert_eq!(line.orientation, Orientation::Horizontal);
        assert!(line.detection_score > 0.9);
        assert!((0.0..=1.0).contains(&line.recognition_confidence));
        assert!(line.recognition_confidence > 0.5);
        for point in line.quad.iter().chain(line.polygon.iter()) {
            assert!((0.0..=1023.0).contains(&point[0]));
            assert!((0.0..=1023.0).contains(&point[1]));
        }
    }

    #[test]
    fn error_display_messages_are_descriptive() {
        let err = OronoError::ChecksumMismatch {
            file: "vocab.json".to_string(),
            expected: "aaa".to_string(),
            actual: "bbb".to_string(),
        };
        let msg = err.to_string();
        assert!(msg.contains("vocab.json"));
        assert!(msg.contains("aaa"));
        assert!(msg.contains("bbb"));
    }
}
