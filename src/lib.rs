//! Independent pure-Rust OCR library for the [Orono Tiny](https://huggingface.co/Mori-kamiyama/orono-tiny)
//! Japanese vertical and horizontal text recognition models.
//!
//! This crate intentionally returns raw detected and recognized text lines without
//! imposing a reading-order algorithm, keeping model footprint under 30 MB and
//! allowing callers (such as `pdfukei`) to apply their own layout ordering.

mod backend;
mod config;
mod detect;
mod error;
mod loader;
mod manifest;
mod recognize;
mod types;
mod vocab;

use std::fmt;
use std::path::Path;
#[cfg(feature = "download")]
use std::path::PathBuf;

use image::DynamicImage;

use crate::backend::InferenceBackend;
pub use crate::config::OronoConfig;
pub use crate::error::OronoError;
use crate::loader::ModelBundle;
pub use crate::types::{DetectedLine, ModelBytes, Orientation, RuntimeKind, TextLine};
use crate::vocab::Vocab;

/// Entry point for running Orono Tiny line detection and line recognition.
pub struct OronoOcr {
    #[allow(dead_code)]
    backend: Box<dyn InferenceBackend>,
    config: OronoConfig,
    /// Set once the runtime backends are wired to a loaded bundle (PBI-006).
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
    #[cfg(feature = "download")]
    pub fn from_pretrained(
        cache_dir: Option<PathBuf>,
        config: OronoConfig,
    ) -> Result<Self, OronoError> {
        config.validate()?;
        let _ = cache_dir;
        Self::ensure_runtime_compiled(config.runtime)?;
        Err(OronoError::Download(
            "Hugging Face downloader will be wired in PBI-007".to_string(),
        ))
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

    fn from_loaded_bundle(bundle: ModelBundle, config: OronoConfig) -> Result<Self, OronoError> {
        let _ = (bundle, config);
        Err(OronoError::BackendInit(
            "runtime backends will be wired in PBI-006".to_string(),
        ))
    }

    /// Returns the active engine configuration.
    pub fn config(&self) -> &OronoConfig {
        &self.config
    }

    /// Warms up the detector and representative recognizer shapes.
    pub fn warmup(&mut self) -> Result<(), OronoError> {
        let _ = &mut self.backend;
        Ok(())
    }

    /// Runs line detection followed by line recognition on `image`, returning raw lines.
    pub fn recognize(&mut self, image: &DynamicImage) -> Result<Vec<TextLine>, OronoError> {
        let detected = self.detect(image)?;
        self.recognize_detected(image, &detected)
    }

    /// Runs Koume line detection only, returning raw line geometries and orientations.
    pub fn detect(&mut self, image: &DynamicImage) -> Result<Vec<DetectedLine>, OronoError> {
        detect::detect_lines(self.backend.as_mut(), image, &self.config)
    }

    /// Runs Kibinago line recognition on pre-detected lines.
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
