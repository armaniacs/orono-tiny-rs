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
mod page;
mod page_budget;
mod pages;
mod parallel;
mod recognize;
mod ruby;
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
pub use crate::pages::PagesOptions;
pub use crate::types::{DetectedLine, ModelBytes, Orientation, RuntimeKind, TextLine};
use crate::vocab::Vocab;

/// Internal test-support helpers for offline loopback HTTP integration tests.
#[cfg(feature = "download")]
#[doc(hidden)]
pub mod __download_test_support {
    use std::path::{Path, PathBuf};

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

    pub fn resolve_cache_dir_with(
        explicit: Option<PathBuf>,
        env_override: Option<&str>,
        platform_cache_base: Option<PathBuf>,
        revision: &str,
    ) -> Result<PathBuf, OronoError> {
        crate::download::resolve_cache_dir_with(
            explicit,
            env_override,
            platform_cache_base,
            revision,
        )
    }

    pub fn ensure_asset_with_initial_part_path(
        cache_dir: &Path,
        base_url: &str,
        filename: &str,
        expected_sha256: &str,
        initial_part_path: PathBuf,
    ) -> Result<(), OronoError> {
        let mut first = Some(initial_part_path);
        let mut provider = |dir: &Path, name: &str| match first.take() {
            Some(path) => path,
            None => crate::download::temp_part_path(dir, name),
        };
        crate::download::ensure_assets_with_max_bytes_and_part_path(
            cache_dir,
            base_url,
            &[(filename, expected_sha256)],
            crate::manifest::AssetByteLimits::OFFICIAL.max_bytes(),
            &mut provider,
        )
    }
}

/// Classifies errors from the initial cache load that a fresh download could fix.
///
/// Exhaustive without a wildcard so a newly added [`OronoError`] variant forces an explicit
/// recovery decision at compile time.
#[cfg(feature = "download")]
fn is_cache_recoverable_error(err: &OronoError) -> bool {
    match err {
        OronoError::MissingModelFile(_)
        | OronoError::ChecksumMismatch { .. }
        | OronoError::ModelFormat { .. } => true,
        OronoError::InvalidConfig(_)
        | OronoError::InvalidVocab(_)
        | OronoError::UnsupportedRuntime(_)
        | OronoError::BackendInit(_)
        | OronoError::Inference(_)
        | OronoError::UnexpectedOutputShape { .. }
        | OronoError::InputTooLarge { .. }
        | OronoError::BudgetExceeded(_)
        | OronoError::Download(_)
        | OronoError::Io { .. } => false,
    }
}

/// Loads the cached bundle once; only failures that re-downloading could fix fall back to
/// `download` followed by a single reload. Any other error is returned unchanged.
#[cfg(feature = "download")]
fn load_with_cache_fallback<T>(
    dir: &Path,
    mut load: impl FnMut(&Path) -> Result<T, OronoError>,
    mut download: impl FnMut(&Path) -> Result<(), OronoError>,
) -> Result<T, OronoError> {
    match load(dir) {
        Ok(loaded) => Ok(loaded),
        Err(err) if is_cache_recoverable_error(&err) => {
            download(dir)?;
            load(dir)
        }
        Err(err) => Err(err),
    }
}

/// Entry point for running Orono Tiny line detection and line recognition.
pub struct OronoOcr {
    #[allow(dead_code)]
    backend: Box<dyn InferenceBackend>,
    config: OronoConfig,
    #[allow(dead_code)]
    vocab: Option<Vocab>,
    /// Cross-page memory accounting shared by every call on this engine.
    page_budget: crate::page_budget::PageBudget,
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
    ///
    /// Each asset must be no larger than its per-file limit (64 MiB for each ONNX model
    /// and 8 MiB for `vocab.json`). This check runs before SHA-256 verification and JSON
    /// parsing, and applies regardless of [`OronoConfig::verify_sha256`]. An oversized
    /// asset returns [`OronoError::ModelFormat`] whose `file` names the asset and whose
    /// `reason` states the byte limit. A zero-byte ONNX input still returns
    /// [`OronoError::ModelFormat`] with the reason `file is empty`.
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
    /// 2. `ORONO_CACHE_DIR` environment variable (when set and non-blank)
    /// 3. Platform standard cache directory (`<os_cache>/orono-tiny/<revision>`)
    ///
    /// Unlike earlier versions there is no fallback to the shared system temporary directory.
    ///
    /// # Errors
    ///
    /// Returns [`OronoError::Download`] when no cache directory can be determined (explicit
    /// argument absent, `ORONO_CACHE_DIR` unset or blank, and no platform cache base such as
    /// `HOME`/`XDG_CACHE_HOME`/`LOCALAPPDATA`). Set `ORONO_CACHE_DIR` to a writable directory
    /// to select the cache location explicitly. Also returns download and cache-load errors
    /// as described below.
    ///
    /// A cache-load failure triggers a download and reload only when re-downloading can fix
    /// it ([`OronoError::MissingModelFile`], [`OronoError::ChecksumMismatch`], or
    /// [`OronoError::ModelFormat`]). Local failures such as [`OronoError::Io`] or
    /// [`OronoError::InvalidVocab`] are returned unchanged without touching the network.
    #[cfg(feature = "download")]
    pub fn from_pretrained(
        cache_dir: Option<PathBuf>,
        config: OronoConfig,
    ) -> Result<Self, OronoError> {
        config.validate()?;
        Self::ensure_runtime_compiled(config.runtime)?;
        let dir = download::resolve_cache_dir(cache_dir)?;
        // Hash and read each cached file in a single pass; the downloader's own pre-check
        // would read and hash every file a second time. Only cache failures that a fresh
        // download can repair fall back to the network.
        let loaded = load_with_cache_fallback(
            &dir,
            |dir| ModelBundle::from_dir(dir, true),
            |dir| download::ensure_official_models(Some(dir.to_path_buf())).map(|_| ()),
        )?;
        Self::from_loaded_bundle(loaded, config)
    }

    /// Internal constructor for injecting an [`InferenceBackend`] implementation or test mock.
    #[allow(dead_code)]
    pub(crate) fn from_backend(
        backend: Box<dyn InferenceBackend>,
        config: OronoConfig,
    ) -> Result<Self, OronoError> {
        config.validate()?;
        let page_budget = crate::page_budget::PageBudget::new(config.page_memory_budget_bytes);
        Ok(Self {
            backend,
            config,
            vocab: None,
            page_budget,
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
        let page_budget = crate::page_budget::PageBudget::new(config.page_memory_budget_bytes);
        let backend = create_backend(
            config.runtime,
            &bundle,
            crate::backend::BackendOptions::from(&config),
        )?;
        Ok(Self {
            backend,
            config,
            vocab: Some(bundle.vocab),
            page_budget,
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
        crate::backend::run_detector_guarded(self.backend.as_ref(), &blank, &valid)?;

        for orientation in [Orientation::Vertical, Orientation::Horizontal] {
            for frames in WARMUP_FRAMES {
                let packed = vec![0.0f32; frames * KIBINAGO_FRAME_WIDTH * KIBINAGO_SHORT_SIDE];
                crate::backend::run_recognizer_guarded(
                    self.backend.as_ref(),
                    orientation,
                    1,
                    frames,
                    &packed,
                )?;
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
        self.recognize_shared(image)
    }

    /// [`OronoOcr::recognize`] through a shared reference, safe to call from
    /// several threads at once with the same engine.
    ///
    /// With the default configuration (no fixed-shape recognizer plans), pages
    /// run independently and share the detector's thread pool. With
    /// [`OronoConfig::plan_cache_capacity`] set to `Some(n)` with `n > 0`, the
    /// recognizer calls are serialized internally by a mutex.
    pub fn recognize_shared(&self, image: &DynamicImage) -> Result<Vec<TextLine>, OronoError> {
        let (width, height) = (image.width(), image.height());
        if width == 0 || height == 0 {
            return Ok(Vec::new());
        }
        let (dims, _reservation) = self.reserve_page_memory(width, height)?;
        let page = crate::page::PreparedPage::from_dynamic(image, dims)?;
        let detected =
            crate::detect::detect_lines_on_page(self.backend.as_ref(), &page, &self.config)?;
        if detected.is_empty() {
            return Ok(Vec::new());
        }
        let vocab = self.require_vocab()?;
        self.recognize_prepared(vocab, &page, &detected)
    }

    /// Runs Koume line detection only, returning raw line geometries and orientations.
    pub fn detect(&mut self, image: &DynamicImage) -> Result<Vec<DetectedLine>, OronoError> {
        self.detect_shared(image)
    }

    /// [`OronoOcr::detect`] through a shared reference, safe to call from
    /// several threads at once with the same engine.
    pub fn detect_shared(&self, image: &DynamicImage) -> Result<Vec<DetectedLine>, OronoError> {
        let (dims, _reservation) = self.reserve_page_memory(image.width(), image.height())?;
        detect::detect_lines(self.backend.as_ref(), image, &self.config, dims)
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
        self.recognize_detected_shared(image, lines)
    }

    /// [`OronoOcr::recognize_detected`] through a shared reference, safe to call
    /// from several threads at once with the same engine.
    pub fn recognize_detected_shared(
        &self,
        image: &DynamicImage,
        lines: &[DetectedLine],
    ) -> Result<Vec<TextLine>, OronoError> {
        // Order matters and is pinned by tests: empty lines short-circuit before
        // vocabulary, and the vocabulary check precedes size/line validation.
        if lines.is_empty() {
            return Ok(Vec::new());
        }
        let vocab = self.require_vocab()?;
        let (dims, _reservation) = self.reserve_page_memory(image.width(), image.height())?;
        let Some(prepared) =
            crate::recognize::prepare_detected_input(image, lines, &self.config, dims)?
        else {
            return Ok(Vec::new());
        };
        self.recognize_prepared(vocab, &prepared.page, prepared.lines())
    }

    /// Reserves one page's estimated memory from the engine-wide budget.
    ///
    /// Returns the validated dimensions so the caller's page preparation does
    /// not check the same size limits again. The guard releases the reservation
    /// on drop, so success, error and panic paths all return the bytes.
    /// Oversized pages reserve the whole budget and run alone instead of
    /// waiting forever.
    fn reserve_page_memory(
        &self,
        width: u32,
        height: u32,
    ) -> Result<
        (
            crate::page::PageDims,
            crate::page_budget::PageReservation<'_>,
        ),
        OronoError,
    > {
        let dims = crate::page::PageDims::checked(width, height)?;
        let reservation = self
            .page_budget
            .reserve(crate::page_budget::estimated_page_bytes(width, height));
        Ok((dims, reservation))
    }

    /// Single source of the vocabulary-not-loaded error shared by recognition paths.
    fn require_vocab(&self) -> Result<&Vocab, OronoError> {
        self.vocab.as_ref().ok_or_else(|| {
            OronoError::Inference("recognition vocabulary is not loaded".to_string())
        })
    }

    /// Private recognition core for a validated page and line list.
    fn recognize_prepared(
        &self,
        vocab: &Vocab,
        page: &crate::page::PreparedPage<'_>,
        lines: &[DetectedLine],
    ) -> Result<Vec<TextLine>, OronoError> {
        crate::recognize::recognize_lines_on_page(
            self.backend.as_ref(),
            vocab,
            page,
            lines,
            &self.config,
        )
    }

    fn ensure_runtime_compiled(runtime: RuntimeKind) -> Result<(), OronoError> {
        if runtime.capabilities().compiled {
            Ok(())
        } else {
            Err(OronoError::UnsupportedRuntime(runtime))
        }
    }
}

// The shared engine is the basis of the concurrent page API; keep the bound from
// silently regressing when a backend field or trait method changes.
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<OronoOcr>();
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{DetectorLogits, RecognizerOutput, VOCAB_SIZE};
    use crate::vocab::Vocab;
    use std::sync::{Arc, Mutex};

    struct MockBackend {
        fail_detector: bool,
    }

    impl InferenceBackend for MockBackend {
        fn run_detector(&self, _x: &[f32], _valid: &[bool]) -> Result<DetectorLogits, OronoError> {
            if self.fail_detector {
                return Err(OronoError::Inference("simulated failure".to_string()));
            }
            Ok(vec![0.0; 2 * 1024 * 1024].into())
        }

        fn run_recognizer(
            &self,
            _orientation: Orientation,
            batch: usize,
            frames: usize,
            _x: &[f32],
        ) -> Result<RecognizerOutput, OronoError> {
            Ok((frames, vec![0.0; batch * frames * 8708]).into())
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
        let backend = MockBackend {
            fail_detector: true,
        };
        let err = backend.run_detector(&[], &[]).unwrap_err();
        assert!(matches!(err, OronoError::Inference(_)));
        assert!(err.to_string().contains("simulated failure"));
    }

    struct PanickingRecognizerBackend {
        detector_calls: std::sync::atomic::AtomicUsize,
        recognizer_calls: std::sync::atomic::AtomicUsize,
        payload: PanicPayload,
    }

    enum PanicPayload {
        Message,
        Opaque,
    }

    impl InferenceBackend for PanickingRecognizerBackend {
        fn run_detector(&self, _x: &[f32], _valid: &[bool]) -> Result<DetectorLogits, OronoError> {
            self.detector_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(vec![0.0; 2 * 1024 * 1024].into())
        }

        fn run_recognizer(
            &self,
            _orientation: Orientation,
            _batch: usize,
            _frames: usize,
            _x: &[f32],
        ) -> Result<RecognizerOutput, OronoError> {
            self.recognizer_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match self.payload {
                PanicPayload::Message => panic!("mock recognizer crash"),
                PanicPayload::Opaque => std::panic::panic_any(42u8),
            }
        }
    }

    #[test]
    fn warmup_converts_recognizer_panic_into_inference_error() {
        let mut engine = OronoOcr::from_backend(
            Box::new(PanickingRecognizerBackend {
                detector_calls: std::sync::atomic::AtomicUsize::new(0),
                recognizer_calls: std::sync::atomic::AtomicUsize::new(0),
                payload: PanicPayload::Message,
            }),
            OronoConfig::default(),
        )
        .expect("valid config must construct");
        let err = engine.warmup().unwrap_err();
        assert!(
            matches!(
                err,
                OronoError::Inference(ref message)
                    if message == "recognizer panicked: mock recognizer crash"
            ),
            "{err:?}"
        );
    }

    #[test]
    fn warmup_recognizer_panic_preserves_non_string_payload_message() {
        let mut engine = OronoOcr::from_backend(
            Box::new(PanickingRecognizerBackend {
                detector_calls: std::sync::atomic::AtomicUsize::new(0),
                recognizer_calls: std::sync::atomic::AtomicUsize::new(0),
                payload: PanicPayload::Opaque,
            }),
            OronoConfig::default(),
        )
        .expect("valid config must construct");
        let err = engine.warmup().unwrap_err();
        assert!(
            matches!(
                err,
                OronoError::Inference(ref message)
                    if message == "recognizer panicked: non-string panic payload"
            ),
            "{err:?}"
        );
    }

    #[test]
    fn warmup_preserves_detector_then_recognizer_call_order() {
        #[derive(Debug, PartialEq)]
        struct Call {
            kind: &'static str,
            orientation: Orientation,
            batch: usize,
            frames: usize,
            input_len: usize,
        }

        struct SharedCalls(Arc<Mutex<Vec<Call>>>);

        impl InferenceBackend for SharedCalls {
            fn run_detector(
                &self,
                _x: &[f32],
                _valid: &[bool],
            ) -> Result<DetectorLogits, OronoError> {
                self.0.lock().unwrap().push(Call {
                    kind: "detector",
                    orientation: Orientation::Horizontal,
                    batch: 0,
                    frames: 0,
                    input_len: 0,
                });
                Ok(vec![0.0; 2 * 1024 * 1024].into())
            }

            fn run_recognizer(
                &self,
                orientation: Orientation,
                batch: usize,
                frames: usize,
                x: &[f32],
            ) -> Result<RecognizerOutput, OronoError> {
                self.0.lock().unwrap().push(Call {
                    kind: "recognizer",
                    orientation,
                    batch,
                    frames,
                    input_len: x.len(),
                });
                Ok((frames, vec![0.0; batch * frames * VOCAB_SIZE]).into())
            }
        }

        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut engine = OronoOcr::from_backend(
            Box::new(SharedCalls(Arc::clone(&calls))),
            OronoConfig::default(),
        )
        .expect("valid config must construct");
        engine.warmup().expect("warmup must succeed");

        let calls = calls.lock().unwrap();
        let per_frame = crate::backend::KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE;
        let recognizer = |orientation, frames| Call {
            kind: "recognizer",
            orientation,
            batch: 1,
            frames,
            input_len: frames * per_frame,
        };
        let expected = [
            Call {
                kind: "detector",
                orientation: Orientation::Horizontal,
                batch: 0,
                frames: 0,
                input_len: 0,
            },
            recognizer(Orientation::Vertical, 8),
            recognizer(Orientation::Vertical, 32),
            recognizer(Orientation::Horizontal, 8),
            recognizer(Orientation::Horizontal, 32),
        ];
        assert_eq!(*calls, expected);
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
                &self,
                _x: &[f32],
                _valid: &[bool],
            ) -> Result<DetectorLogits, OronoError> {
                Ok(self.detector_logits.clone().into())
            }

            fn run_recognizer(
                &self,
                _orientation: Orientation,
                batch: usize,
                frames: usize,
                _x: &[f32],
            ) -> Result<RecognizerOutput, OronoError> {
                // Frame 0 peaks at token 1 ("あ"); every other frame is blank.
                let mut logits = vec![-1.0f32; batch * frames * VOCAB_SIZE];
                for item in 0..batch {
                    let base = item * frames * VOCAB_SIZE;
                    logits[base] = -1.0;
                    logits[base + 1] = 10.0;
                }
                Ok((frames, logits).into())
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

        let image = DynamicImage::new_rgb8(1024, 1024);
        let shared = engine
            .recognize_shared(&image)
            .expect("shared recognition must succeed");
        let staged_engine = OronoOcr::from_backend(
            Box::new(PipelineBackend::with_horizontal_bar()),
            OronoConfig::default(),
        )
        .expect("valid config must construct")
        .with_vocab(fixture_vocab());
        let detected = staged_engine
            .detect_shared(&image)
            .expect("detection must succeed");
        let staged = staged_engine
            .recognize_detected_shared(&image, &detected)
            .expect("recognition must succeed");
        assert_eq!(shared, staged);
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

    #[cfg(feature = "download")]
    mod cache_recoverable_classification {
        use super::*;
        use std::io::{Error, ErrorKind};
        use std::path::{Path, PathBuf};

        #[test]
        fn recoverable_errors_trigger_download_fallback() {
            assert!(is_cache_recoverable_error(&OronoError::MissingModelFile(
                PathBuf::from("/cache/koume_int8_light.onnx")
            )));
            assert!(is_cache_recoverable_error(&OronoError::ChecksumMismatch {
                file: "koume_int8_light.onnx".to_string(),
                expected: "a".to_string(),
                actual: "b".to_string(),
            }));
            assert!(is_cache_recoverable_error(&OronoError::ModelFormat {
                file: "koume_int8_light.onnx".to_string(),
                reason: "file is empty".to_string(),
            }));
        }

        #[test]
        fn io_errors_never_trigger_download_fallback() {
            for kind in [
                ErrorKind::PermissionDenied,
                ErrorKind::InvalidInput,
                ErrorKind::InvalidData,
                ErrorKind::Other,
                ErrorKind::NotFound,
            ] {
                let err = OronoError::io(
                    "reading model file",
                    "/cache/koume_int8_light.onnx",
                    Error::new(kind, "test io error"),
                );
                assert!(
                    !is_cache_recoverable_error(&err),
                    "Io({kind:?}) must not be classified as recoverable"
                );
            }
        }

        #[test]
        fn invalid_vocab_and_other_errors_never_trigger_download_fallback() {
            let non_recoverable = [
                OronoError::InvalidVocab("bad entries".to_string()),
                OronoError::InvalidConfig("bad config".to_string()),
                OronoError::UnsupportedRuntime(RuntimeKind::Ort),
                OronoError::BackendInit("init failed".to_string()),
                OronoError::Inference("inference failed".to_string()),
                OronoError::UnexpectedOutputShape {
                    expected: "1x2".to_string(),
                    actual: "1x3".to_string(),
                },
                OronoError::InputTooLarge {
                    width: 10,
                    height: 10,
                    max_side: 5,
                    max_pixels: 25,
                },
                OronoError::BudgetExceeded("over budget".to_string()),
                OronoError::Download("download failed".to_string()),
            ];
            for err in &non_recoverable {
                assert!(
                    !is_cache_recoverable_error(err),
                    "{err:?} must not be classified as recoverable"
                );
            }
        }

        #[test]
        fn non_recoverable_error_skips_downloader_and_preserves_error() {
            let mut download_called = false;
            let err = load_with_cache_fallback(
                Path::new("/cache"),
                |_| {
                    Err::<u8, _>(OronoError::io(
                        "reading model file",
                        "/cache/koume_int8_light.onnx",
                        Error::new(ErrorKind::PermissionDenied, "denied"),
                    ))
                },
                |_| {
                    download_called = true;
                    Ok(())
                },
            )
            .expect_err("non-recoverable error must be returned");
            assert!(!download_called, "downloader must not be called");
            assert!(
                matches!(
                    err,
                    OronoError::Io {
                        operation: "reading model file",
                        ref path,
                        ..
                    } if path == Path::new("/cache/koume_int8_light.onnx")
                ),
                "original Io error must be preserved, got {err:?}"
            );
        }

        #[test]
        fn invalid_vocab_skips_downloader_and_preserves_error() {
            let mut download_called = false;
            let err = load_with_cache_fallback(
                Path::new("/cache"),
                |_| Err::<u8, _>(OronoError::InvalidVocab("bad entries".to_string())),
                |_| {
                    download_called = true;
                    Ok(())
                },
            )
            .expect_err("InvalidVocab must be returned");
            assert!(!download_called, "downloader must not be called");
            assert!(matches!(err, OronoError::InvalidVocab(ref msg) if msg == "bad entries"));
        }

        #[test]
        fn recoverable_error_downloads_then_reloads() {
            let mut attempts = 0;
            let mut download_calls = 0;
            let loaded = load_with_cache_fallback(
                Path::new("/cache"),
                |dir| {
                    assert_eq!(dir, Path::new("/cache"));
                    attempts += 1;
                    if attempts == 1 {
                        Err(OronoError::MissingModelFile(PathBuf::from(
                            "/cache/koume_int8_light.onnx",
                        )))
                    } else {
                        Ok("loaded")
                    }
                },
                |dir| {
                    assert_eq!(dir, Path::new("/cache"));
                    download_calls += 1;
                    Ok(())
                },
            )
            .expect("recoverable error must fall back and reload");
            assert_eq!(loaded, "loaded");
            assert_eq!(attempts, 2);
            assert_eq!(download_calls, 1);
        }

        #[test]
        fn success_fast_path_does_not_download_or_reload() {
            let mut attempts = 0;
            let mut download_called = false;
            let loaded = load_with_cache_fallback(
                Path::new("/cache"),
                |_| {
                    attempts += 1;
                    Ok("cached")
                },
                |_| {
                    download_called = true;
                    Ok(())
                },
            )
            .expect("cache hit must succeed");
            assert_eq!(loaded, "cached");
            assert_eq!(attempts, 1);
            assert!(!download_called);
        }

        #[test]
        fn from_pretrained_returns_original_io_error_without_downloading() {
            let dir = std::env::temp_dir().join(format!(
                "orono_tiny_pbi94_io_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ));
            std::fs::create_dir_all(dir.join("koume_int8_light.onnx")).unwrap();
            let err = OronoOcr::from_pretrained(Some(dir.clone()), OronoConfig::default())
                .expect_err("directory in place of model file must fail");
            assert!(
                matches!(
                    err,
                    OronoError::Io {
                        operation: "reading model file",
                        ref source,
                        ..
                    } if source.kind() == ErrorKind::InvalidInput
                ),
                "expected original Io(InvalidInput), got {err:?}"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    fn shared_test_vocab() -> Vocab {
        let mut entries = vec![String::new(), "あ".to_string()];
        entries.extend((2..VOCAB_SIZE).map(|index| format!("v{index}")));
        let json = serde_json::to_vec(&entries).expect("fixture vocab must serialize");
        Vocab::from_json_bytes(&json).expect("fixture vocab must parse")
    }

    /// Backend whose decoded token depends on the pixel content of the crop.
    struct ContentBackend;

    impl InferenceBackend for ContentBackend {
        fn run_detector(&self, _x: &[f32], _valid: &[bool]) -> Result<DetectorLogits, OronoError> {
            Ok(vec![0.0; 2 * 1024 * 1024].into())
        }

        fn run_recognizer(
            &self,
            _orientation: Orientation,
            batch: usize,
            frames: usize,
            x: &[f32],
        ) -> Result<RecognizerOutput, OronoError> {
            let item_len =
                frames * crate::backend::KIBINAGO_FRAME_WIDTH * crate::backend::KIBINAGO_SHORT_SIDE;
            let steps = frames;
            let mut logits = vec![-1.0f32; batch * steps * VOCAB_SIZE];
            for item in 0..batch {
                let start = item * item_len;
                let sum: f32 = x[start..start + item_len].iter().sum();
                let token = 1 + (sum.to_bits() as usize % (VOCAB_SIZE - 1));
                logits[item * steps * VOCAB_SIZE + token] = 10.0;
            }
            Ok((steps, logits).into())
        }

        fn recognizer_parallelism(&self) -> usize {
            2
        }
    }

    fn horizontal_line() -> DetectedLine {
        let quad = [[10.0, 10.0], [110.0, 10.0], [110.0, 30.0], [10.0, 30.0]];
        DetectedLine {
            quad,
            polygon: quad.to_vec(),
            orientation: Orientation::Horizontal,
            detection_score: 0.9,
        }
    }

    #[test]
    fn shared_backend_concurrent_calls_match_serial_results() {
        let engine = Arc::new(
            OronoOcr::from_backend(Box::new(ContentBackend), OronoConfig::default())
                .expect("valid config must construct")
                .with_vocab(shared_test_vocab()),
        );
        let pages: Vec<DynamicImage> = (0..8u8)
            .map(|value| {
                let pixel = image::Rgb([value * 20, 255 - value * 20, value * 10]);
                DynamicImage::ImageRgb8(image::RgbImage::from_pixel(128, 128, pixel))
            })
            .collect();
        let lines = vec![horizontal_line()];
        let serial: Vec<Vec<TextLine>> = pages
            .iter()
            .map(|page| {
                engine
                    .recognize_detected_shared(page, &lines)
                    .expect("serial call must succeed")
            })
            .collect();
        assert!(serial.iter().all(|lines| !lines.is_empty()));
        assert_ne!(
            serial[0][0].text, serial[1][0].text,
            "fixture pages must produce distinct tokens"
        );

        let barrier = std::sync::Barrier::new(4);
        let concurrent: Vec<Mutex<Option<Vec<TextLine>>>> =
            (0..pages.len()).map(|_| Mutex::new(None)).collect();
        std::thread::scope(|scope| {
            for worker in 0..4 {
                let engine = Arc::clone(&engine);
                let pages = &pages;
                let lines = &lines;
                let concurrent = &concurrent;
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    for index in (worker..pages.len()).step_by(4) {
                        let lines = engine
                            .recognize_detected_shared(&pages[index], lines)
                            .expect("concurrent call must succeed");
                        *concurrent[index].lock().unwrap() = Some(lines);
                    }
                });
            }
        });
        for index in 0..pages.len() {
            let concurrent_lines = concurrent[index].lock().unwrap().take().unwrap();
            assert_eq!(
                concurrent_lines, serial[index],
                "page {index} differs between serial and shared calls"
            );
        }
    }

    struct PanicOnceBackend {
        calls: std::sync::atomic::AtomicUsize,
    }

    impl InferenceBackend for PanicOnceBackend {
        fn run_detector(&self, _x: &[f32], _valid: &[bool]) -> Result<DetectorLogits, OronoError> {
            if self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                panic!("simulated worker panic");
            }
            Ok(vec![0.0; 2 * 1024 * 1024].into())
        }

        fn run_recognizer(
            &self,
            _orientation: Orientation,
            batch: usize,
            frames: usize,
            _x: &[f32],
        ) -> Result<RecognizerOutput, OronoError> {
            Ok((frames, vec![0.0; batch * frames * VOCAB_SIZE]).into())
        }
    }

    /// Backend that always detects no lines.
    struct BlankDetectorBackend;

    impl InferenceBackend for BlankDetectorBackend {
        fn run_detector(&self, _x: &[f32], _valid: &[bool]) -> Result<DetectorLogits, OronoError> {
            Ok(vec![-5.0; 2 * 1024 * 1024].into())
        }

        fn run_recognizer(
            &self,
            _orientation: Orientation,
            _batch: usize,
            _frames: usize,
            _x: &[f32],
        ) -> Result<RecognizerOutput, OronoError> {
            Err(OronoError::Inference("unused".to_string()))
        }
    }

    /// Backend that always detects one horizontal line.
    struct FixedLineBackend;

    impl InferenceBackend for FixedLineBackend {
        fn run_detector(&self, _x: &[f32], _valid: &[bool]) -> Result<DetectorLogits, OronoError> {
            const SIZE: usize = 1024;
            let mut logits = vec![-5.0f32; 2 * SIZE * SIZE];
            for y in 600..=620 {
                for x in 300..=700 {
                    logits[y * SIZE + x] = 5.0;
                    logits[SIZE * SIZE + y * SIZE + x] = 5.0;
                }
            }
            Ok(logits.into())
        }

        fn run_recognizer(
            &self,
            _orientation: Orientation,
            _batch: usize,
            _frames: usize,
            _x: &[f32],
        ) -> Result<RecognizerOutput, OronoError> {
            Err(OronoError::Inference("unused".to_string()))
        }
    }

    #[test]
    fn recognize_shared_preserves_empty_and_vocabulary_error_ordering() {
        let blank_engine =
            OronoOcr::from_backend(Box::new(BlankDetectorBackend), OronoConfig::default())
                .expect("valid config must construct");
        assert!(blank_engine
            .recognize_shared(&DynamicImage::new_rgb8(0, 0))
            .expect("zero-sized image must succeed")
            .is_empty());
        assert!(blank_engine
            .recognize_shared(&DynamicImage::new_rgb8(64, 64))
            .expect("blank page must succeed")
            .is_empty());

        let line_engine =
            OronoOcr::from_backend(Box::new(FixedLineBackend), OronoConfig::default())
                .expect("valid config must construct");
        let err = line_engine
            .recognize_shared(&DynamicImage::new_rgb8(1024, 1024))
            .unwrap_err();
        assert!(
            matches!(
                err,
                OronoError::Inference(ref message)
                    if message == "recognition vocabulary is not loaded"
            ),
            "{err:?}"
        );

        let tall =
            DynamicImage::ImageLuma8(image::GrayImage::new(1, crate::page::MAX_INPUT_SIDE + 1));
        let err = line_engine.recognize_shared(&tall).unwrap_err();
        assert!(matches!(err, OronoError::InputTooLarge { .. }), "{err:?}");
    }

    #[test]
    fn recognize_detected_shared_preserves_empty_vocabulary_and_size_ordering() {
        let line = DetectedLine {
            quad: [[10.0, 10.0], [100.0, 10.0], [100.0, 40.0], [10.0, 40.0]],
            polygon: vec![[10.0, 10.0], [100.0, 40.0]],
            orientation: Orientation::Horizontal,
            detection_score: 0.9,
        };
        let tall =
            DynamicImage::ImageLuma8(image::GrayImage::new(1, crate::page::MAX_INPUT_SIDE + 1));
        let no_vocab =
            OronoOcr::from_backend(Box::new(BlankDetectorBackend), OronoConfig::default())
                .expect("valid config must construct");

        assert!(no_vocab
            .recognize_detected_shared(&tall, &[])
            .expect("empty lines short-circuit before image validation")
            .is_empty());

        let err = no_vocab
            .recognize_detected_shared(&tall, std::slice::from_ref(&line))
            .unwrap_err();
        assert!(
            matches!(
                err,
                OronoError::Inference(ref message)
                    if message == "recognition vocabulary is not loaded"
            ),
            "{err:?}"
        );

        let with_vocab =
            OronoOcr::from_backend(Box::new(BlankDetectorBackend), OronoConfig::default())
                .expect("valid config must construct")
                .with_vocab(shared_test_vocab());
        let err = with_vocab
            .recognize_detected_shared(&tall, std::slice::from_ref(&line))
            .unwrap_err();
        assert!(matches!(err, OronoError::InputTooLarge { .. }), "{err:?}");
    }

    #[test]
    fn shared_engine_survives_a_panicking_worker() {
        let engine = Arc::new(
            OronoOcr::from_backend(
                Box::new(PanicOnceBackend {
                    calls: std::sync::atomic::AtomicUsize::new(0),
                }),
                OronoConfig::default(),
            )
            .expect("valid config must construct"),
        );
        let image = DynamicImage::new_rgb8(64, 64);
        let barrier = std::sync::Barrier::new(2);
        let outcomes: Vec<Result<Vec<DetectedLine>, OronoError>> = std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for _ in 0..2 {
                let engine = Arc::clone(&engine);
                let image = &image;
                let barrier = &barrier;
                handles.push(scope.spawn(move || {
                    barrier.wait();
                    engine.detect_shared(image)
                }));
            }
            handles
                .into_iter()
                .map(|handle| handle.join().expect("worker must not unwind to the caller"))
                .collect()
        });
        let errors: Vec<_> = outcomes.iter().filter(|result| result.is_err()).collect();
        let successes = outcomes.iter().filter(|result| result.is_ok()).count();
        assert_eq!(errors.len(), 1, "exactly one call must report the panic");
        assert!(
            matches!(errors[0], Err(OronoError::Inference(message)) if message.contains("simulated worker panic"))
        );
        assert_eq!(successes, 1, "the other worker must not be affected");
        assert!(
            engine.detect_shared(&image).is_ok(),
            "the engine must stay usable after a worker panic"
        );
    }
}
