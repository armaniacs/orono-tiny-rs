use crate::error::OronoError;
use crate::types::RuntimeKind;

/// Runtime and postprocessing configuration for [`crate::OronoOcr`].
///
/// Construct with [`OronoConfig::default`] and the `with_*` setters; the struct
/// is `#[non_exhaustive]`, so struct literals are not available to downstream
/// crates and new fields can be added without breaking them.
///
/// ```
/// use orono_tiny::OronoConfig;
///
/// let cfg = OronoConfig::default()
///     .with_det_score_threshold(0.9)
///     .with_max_batch_size(8);
/// assert!(cfg.validate().is_ok());
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct OronoConfig {
    /// ONNX inference backend to use.
    pub runtime: RuntimeKind,
    /// Minimum mean PSE region probability to keep a detected line (`[0.0, 1.0]`).
    pub det_score_threshold: f32,
    /// Minimum connected-component core area (in pixels on the 1024px canvas).
    pub det_min_area: usize,
    /// Maximum number of line crops sharing one padded bucket shape per recognizer batch (`>= 1`).
    ///
    /// Lines are grouped by `(orientation, frame bucket)` (8-frame buckets by
    /// default; see [`OronoConfig::exact_frame_width`] for exact widths), so
    /// their original lengths may differ as long as they share the padded shape. Larger batches
    /// reduce the number of inference calls but raise peak memory. The recognizer
    /// retains every batch's logits (`batch * steps * 8708 * 4` bytes) until the
    /// whole page is decoded, and up to the internal worker count (currently at
    /// most 4) inference calls run concurrently. Concurrency is further bounded
    /// by an internal 256 MiB inflight budget using a working-set multiplier of 6.
    /// Batches may be split below this maximum so concurrent requests fit that
    /// budget together instead of one large batch serializing the page.
    /// Independently, a separate 256 MiB budget bounds the rectified crops of the
    /// whole page and one request's input plus logits (logits are counted twice
    /// as conservative headroom, even though backends now hand over owned
    /// logits); batches are shrunk to fit, and inputs that cannot fit return
    /// [`crate::OronoError::BudgetExceeded`] before any crop is allocated.
    /// See section 10 of the [evaluation report](https://github.com/armaniacs/orono-tiny-rs/blob/main/docs/eval/2026-12-12-ppocrv6-comparison.md) for measured
    /// peak RSS and the estimation formula.
    ///
    /// Output may depend on this value: changing it changes which lines share a
    /// padded input width. Identical output across batch sizes is not guaranteed
    /// for the real models.
    pub max_batch_size: usize,
    /// Whether to verify loaded files against pinned official SHA-256 digests.
    pub verify_sha256: bool,
    /// Optional intra-op thread count override (`Some(n)` with `n >= 1`).
    ///
    /// Only the `ort` runtime honors this value. Combining `Some(_)` with
    /// [`RuntimeKind::Tract`] is rejected by [`OronoConfig::validate`] because
    /// the `tract` backend has no such setting and would silently ignore it.
    pub intra_threads: Option<usize>,
    /// Override for the number of fixed-shape recognizer plans the `tract`
    /// runtime caches. `None` uses the built-in default, which is `0`: no
    /// fixed-shape plan is built, so memory stays low.
    ///
    /// With `Some(n)` and `n > 0`, each distinct `(orientation, batch, frames)`
    /// shape gets its own optimized plan, kept in a least-recently-used cache of
    /// `n` entries. With `0`, every recognizer request runs on one shape-generic
    /// plan per orientation.
    ///
    /// This trades speed for memory. Each cached plan holds roughly 20 MiB. In
    /// the measurements recorded in
    /// `docs/adr/0005-recognizer-plan-cache-option.md`, a cache of 32 raised the
    /// peak RSS of a 10-page run from about 300 MiB to about 680-710 MiB.
    /// Recognition time changed with the workload: about 27% faster on light
    /// pages once every shape had been seen, about 28% slower on light pages
    /// processed once each (plans had to be built), and about 39% faster on
    /// 127-line pages processed once each. `Some(32)` is a reasonable choice
    /// for throughput-oriented services that see many similar pages.
    ///
    /// Output may depend on this value. The two plan kinds can produce slightly
    /// different horizontal recognizer logits for batches of more than one line.
    /// Recognized text matched on every evaluated page, but identical output is
    /// not guaranteed.
    ///
    /// Only the `tract` runtime has such a cache. Combining `Some(_)` with
    /// [`RuntimeKind::Ort`] is rejected by [`OronoConfig::validate`].
    pub plan_cache_capacity: Option<usize>,
    /// Optional detector thread count override (`Some(n)` with `n >= 1`).
    ///
    /// `None` (the default) keeps the automatic setting: the host's available
    /// parallelism clamped to `1..=4`. `Some(n)` builds the detector's private
    /// pool with exactly `n` threads; `Some(1)` runs the detector on the calling
    /// thread without a pool.
    ///
    /// Values above the host's available parallelism are allowed (the OS
    /// scheduler oversubscribes), but they only help when the extra cores are
    /// otherwise idle. Running several engines in one process multiplies the
    /// thread counts, so leave headroom when doing that.
    ///
    /// Only the `tract` runtime honors this value. Combining `Some(_)` with
    /// [`RuntimeKind::Ort`] is rejected by [`OronoConfig::validate`], because
    /// the `ort` backend takes `intra_threads` instead.
    ///
    /// On an Apple M1 (8 cores), 8 detector threads shortened detection by
    /// 7.4% and whole-page time by 6.4% on the synthetic evaluation set; see
    /// `docs/eval/2026-12-15-perf-round2-spike.md` (H2).
    pub detector_threads: Option<usize>,
    /// Whether to exclude ruby (furigana) lines from detection and recognition.
    ///
    /// The default is `false`, which keeps the existing output. When `true`,
    /// lines are excluded only by geometric relation to a body line: parallel
    /// and adjacent to a clearly wider body line, overlapping along the body
    /// line's reading axis, and shorter than the body line. Detection scores
    /// and areas are not used because body lines on dense pages can be as small
    /// as ruby lines.
    ///
    /// This is a heuristic: it was evaluated on the four local evaluation
    /// datasets (46 pages), where it removed the ruby lines of the two
    /// synthetic `vertical_ruby` pages without changing the other 44 pages.
    /// Pages with unusual layout (for example side notes closer to body lines
    /// than ruby is) may lose lines. The option applies to the detected line
    /// list and to `recognize_detected` input; `recognize_pages` inherits it.
    pub exclude_ruby_lines: bool,
    /// Whether to run the recognizer at each line's exact frame width instead
    /// of the default 8-frame bucket.
    ///
    /// The default is `false`, which keeps the 8-frame padding bucket and the
    /// existing output. `true` removes the padding beyond each rectified line's
    /// own 16-pixel-aligned frame count, trading batching for less computation
    /// and memory. On an Apple M1, the synthetic evaluation set improved
    /// recognition median by about 18%, page median by about 3%, and peak RSS
    /// by about 3%; on 127-line pages, recognition improved by about 42%,
    /// page median by about 32%, and peak RSS by about 27%. Measurements are
    /// recorded in
    /// [the evaluation report](https://github.com/armaniacs/orono-tiny-rs/blob/main/docs/eval/2026-12-15-pbi78-exact-frame-width.md).
    ///
    /// Output may differ from the default: exact width changes the model's
    /// effective boundary context, so short lines can lose trailing
    /// characters (for example `(5` instead of `(5)`). On the four local
    /// datasets, the reliable ground-truth sets (synthetic and long_lines)
    /// produced identical text and CER with this option, while the drill set
    /// (whose ground truth is provisional) changed on 10 of 16 pages. Real
    /// pages with confirmed transcripts were not available, so accuracy is
    /// not guaranteed.
    ///
    /// Combining `true` with `plan_cache_capacity = Some(n)` for `n > 0` is
    /// rejected by [`OronoConfig::validate`]: exact widths multiply the fixed
    /// shape keys and would build roughly 20 MiB plans per line shape. The
    /// default cache capacity (`None`/`Some(0)`) is compatible.
    pub exact_frame_width: bool,
    /// Optional cross-page memory budget in bytes for this engine.
    ///
    /// `None` (the default) keeps the previous behavior: pages do not share a
    /// memory limit. With `Some(bytes)`, every page processed by the engine
    /// (including pages run concurrently by [`crate::OronoOcr::recognize_pages`])
    /// reserves an estimate of its transient memory before the RGB8 conversion
    /// and releases it when processing finishes, so the reserved sum never
    /// exceeds the budget. A page larger than the whole budget reserves the
    /// whole budget and runs alone instead of waiting forever.
    ///
    /// The estimate is `width * height * 3` for the RGB8 page plus fixed
    /// per-page working sets for the detector and recognizer. It is an
    /// upper-bound heuristic, not an allocator limit: it bounds concurrency,
    /// never outputs or batching. [`OronoConfig::validate`] rejects `Some(0)`.
    pub page_memory_budget_bytes: Option<usize>,
}

impl Default for OronoConfig {
    fn default() -> Self {
        Self {
            runtime: RuntimeKind::default(),
            det_score_threshold: 0.85,
            det_min_area: 8,
            max_batch_size: 32,
            verify_sha256: true,
            intra_threads: None,
            plan_cache_capacity: None,
            detector_threads: None,
            exclude_ruby_lines: false,
            exact_frame_width: false,
            page_memory_budget_bytes: None,
        }
    }
}

impl OronoConfig {
    /// Sets the inference backend.
    #[must_use]
    pub fn with_runtime(mut self, runtime: RuntimeKind) -> Self {
        self.runtime = runtime;
        self
    }

    /// Sets the minimum detection score (`[0.0, 1.0]`).
    #[must_use]
    pub fn with_det_score_threshold(mut self, threshold: f32) -> Self {
        self.det_score_threshold = threshold;
        self
    }

    /// Sets the minimum connected-component core area.
    #[must_use]
    pub fn with_det_min_area(mut self, area: usize) -> Self {
        self.det_min_area = area;
        self
    }

    /// Sets the maximum recognizer batch size.
    #[must_use]
    pub fn with_max_batch_size(mut self, size: usize) -> Self {
        self.max_batch_size = size;
        self
    }

    /// Enables or disables SHA-256 verification of loaded files.
    #[must_use]
    pub fn with_verify_sha256(mut self, verify: bool) -> Self {
        self.verify_sha256 = verify;
        self
    }

    /// Sets the intra-op thread count override (`ort` runtime only).
    #[must_use]
    pub fn with_intra_threads(mut self, threads: Option<usize>) -> Self {
        self.intra_threads = threads;
        self
    }

    /// Overrides how many fixed-shape recognizer plans the `tract` runtime caches
    /// (`None` and `Some(0)` use only the shape-generic plans; `Some(32)` favors
    /// speed over memory).
    #[must_use]
    pub fn with_plan_cache_capacity(mut self, capacity: Option<usize>) -> Self {
        self.plan_cache_capacity = capacity;
        self
    }

    /// Sets the detector thread count override (`tract` runtime only).
    #[must_use]
    pub fn with_detector_threads(mut self, threads: Option<usize>) -> Self {
        self.detector_threads = threads;
        self
    }

    /// Enables or disables the geometric ruby-line exclusion (default `false`).
    #[must_use]
    pub fn with_exclude_ruby_lines(mut self, exclude: bool) -> Self {
        self.exclude_ruby_lines = exclude;
        self
    }

    /// Enables or disables exact per-line recognizer frame widths (default `false`).
    #[must_use]
    pub fn with_exact_frame_width(mut self, exact: bool) -> Self {
        self.exact_frame_width = exact;
        self
    }

    /// Sets the cross-page memory budget in bytes (`None` disables it).
    #[must_use]
    pub fn with_page_memory_budget_bytes(mut self, budget: Option<usize>) -> Self {
        self.page_memory_budget_bytes = budget;
        self
    }

    /// Validates all configuration parameters.
    ///
    /// Returns [`OronoError::InvalidConfig`] if any parameter is out of its valid range.
    pub fn validate(&self) -> Result<(), OronoError> {
        if !self.det_score_threshold.is_finite() || !(0.0..=1.0).contains(&self.det_score_threshold)
        {
            return Err(OronoError::InvalidConfig(format!(
                "det_score_threshold must be finite and within 0.0..=1.0, got {}",
                self.det_score_threshold
            )));
        }
        if self.det_min_area == 0 {
            return Err(OronoError::InvalidConfig(
                "det_min_area must be at least 1".to_string(),
            ));
        }
        if self.max_batch_size == 0 {
            return Err(OronoError::InvalidConfig(
                "max_batch_size must be at least 1".to_string(),
            ));
        }
        if let Some(0) = self.intra_threads {
            return Err(OronoError::InvalidConfig(
                "intra_threads must be at least 1 when specified".to_string(),
            ));
        }
        let capabilities = self.runtime.capabilities();
        if self.intra_threads.is_some() && !capabilities.intra_threads {
            return Err(OronoError::InvalidConfig(
                "intra_threads is only supported by the ort runtime; the tract runtime ignores it"
                    .to_string(),
            ));
        }
        if self.plan_cache_capacity.is_some() && !capabilities.plan_cache_capacity {
            return Err(OronoError::InvalidConfig(
                "plan_cache_capacity is only supported by the tract runtime; the ort runtime ignores it"
                    .to_string(),
            ));
        }
        if let Some(0) = self.detector_threads {
            return Err(OronoError::InvalidConfig(
                "detector_threads must be at least 1 when specified".to_string(),
            ));
        }
        if self.detector_threads.is_some() && !capabilities.detector_threads {
            return Err(OronoError::InvalidConfig(
                "detector_threads is only supported by the tract runtime; the ort runtime uses intra_threads"
                    .to_string(),
            ));
        }
        if self.exact_frame_width
            && matches!(self.plan_cache_capacity, Some(capacity) if capacity > 0)
        {
            return Err(OronoError::InvalidConfig(
                "exact_frame_width cannot be combined with a non-zero plan_cache_capacity; exact widths multiply fixed-shape plans"
                    .to_string(),
            ));
        }
        if let Some(0) = self.page_memory_budget_bytes {
            return Err(OronoError::InvalidConfig(
                "page_memory_budget_bytes must be at least 1 when specified".to_string(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_sets_every_field() {
        let cfg = OronoConfig::default()
            .with_runtime(RuntimeKind::Ort)
            .with_det_score_threshold(0.5)
            .with_det_min_area(3)
            .with_max_batch_size(7)
            .with_verify_sha256(false)
            .with_intra_threads(Some(2))
            .with_page_memory_budget_bytes(Some(1024));
        assert_eq!(cfg.runtime, RuntimeKind::Ort);
        assert!((cfg.det_score_threshold - 0.5).abs() < f32::EPSILON);
        assert_eq!(cfg.det_min_area, 3);
        assert_eq!(cfg.max_batch_size, 7);
        assert!(!cfg.verify_sha256);
        assert_eq!(cfg.intra_threads, Some(2));
        assert_eq!(cfg.page_memory_budget_bytes, Some(1024));
        assert!(cfg.validate().is_ok());
        assert!(!cfg.exclude_ruby_lines);
        assert!(!cfg.exact_frame_width);
    }

    #[test]
    fn exact_frame_width_defaults_to_false_and_rejects_plan_cache() {
        let cfg = OronoConfig::default();
        assert!(!cfg.exact_frame_width);
        assert!(cfg.validate().is_ok());
        assert!(OronoConfig::default()
            .with_exact_frame_width(true)
            .validate()
            .is_ok());
        assert!(OronoConfig::default()
            .with_exact_frame_width(true)
            .with_plan_cache_capacity(Some(0))
            .validate()
            .is_ok());
        let err = OronoConfig::default()
            .with_exact_frame_width(true)
            .with_plan_cache_capacity(Some(4))
            .validate()
            .unwrap_err();
        assert!(matches!(
            err,
            OronoError::InvalidConfig(ref message)
                if message.contains("exact_frame_width") && message.contains("plan_cache_capacity")
        ));
        assert!(OronoConfig::default()
            .with_plan_cache_capacity(Some(4))
            .validate()
            .is_ok());
    }

    #[test]
    fn exclude_ruby_lines_defaults_to_false_and_builder_sets_it() {
        assert!(!OronoConfig::default().exclude_ruby_lines);
        let cfg = OronoConfig::default().with_exclude_ruby_lines(true);
        assert!(cfg.exclude_ruby_lines);
        assert!(cfg.validate().is_ok());
        assert!(OronoConfig::default()
            .with_runtime(RuntimeKind::Ort)
            .with_exclude_ruby_lines(true)
            .validate()
            .is_ok());
    }

    #[test]
    fn detector_threads_defaults_to_none_and_rejects_zero() {
        let cfg = OronoConfig::default();
        assert_eq!(cfg.detector_threads, None);
        assert!(cfg.validate().is_ok());
        for threads in [1, 4, 8, 64] {
            let cfg = OronoConfig::default().with_detector_threads(Some(threads));
            assert_eq!(cfg.detector_threads, Some(threads));
            assert!(cfg.validate().is_ok(), "threads={threads}");
        }
        let err = OronoConfig::default()
            .with_detector_threads(Some(0))
            .validate()
            .unwrap_err();
        assert!(matches!(err, OronoError::InvalidConfig(ref m) if m.contains("detector_threads")));
    }

    #[test]
    fn ort_runtime_rejects_detector_threads() {
        let cfg = OronoConfig::default()
            .with_runtime(RuntimeKind::Ort)
            .with_detector_threads(Some(4));
        let err = cfg.validate().unwrap_err();
        assert!(matches!(err, OronoError::InvalidConfig(ref m) if m.contains("detector_threads")));
        assert!(OronoConfig::default()
            .with_runtime(RuntimeKind::Ort)
            .validate()
            .is_ok());
    }

    #[test]
    fn plan_cache_capacity_defaults_to_none() {
        let cfg = OronoConfig::default();
        assert_eq!(cfg.plan_cache_capacity, None);
        for capacity in [0, 16] {
            let cfg = OronoConfig::default().with_plan_cache_capacity(Some(capacity));
            assert_eq!(cfg.plan_cache_capacity, Some(capacity));
            assert!(cfg.validate().is_ok());
        }
    }

    #[test]
    fn ort_runtime_rejects_plan_cache_capacity() {
        let cfg = OronoConfig::default()
            .with_runtime(RuntimeKind::Ort)
            .with_plan_cache_capacity(Some(0));
        let err = cfg.validate().unwrap_err();
        assert!(
            matches!(err, OronoError::InvalidConfig(ref m) if m.contains("plan_cache_capacity"))
        );
        assert!(OronoConfig::default()
            .with_runtime(RuntimeKind::Ort)
            .validate()
            .is_ok());
    }

    #[test]
    fn tract_runtime_rejects_intra_threads() {
        let cfg = OronoConfig::default()
            .with_runtime(RuntimeKind::Tract)
            .with_intra_threads(Some(8));
        let err = cfg.validate().unwrap_err();
        assert!(matches!(err, OronoError::InvalidConfig(ref m) if m.contains("intra_threads")));
    }

    #[test]
    fn max_batch_size_doc_matches_internal_constants() {
        let source = include_str!("config.rs");
        let doc = source
            .split("#[cfg(test)]")
            .next()
            .expect("config.rs has a test module");
        let src = doc
            .replace("///", " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let workers = crate::parallel::MAX_WORKERS;
        let budget_mib = crate::recognize::RECOGNIZER_INFLIGHT_BUDGET_BYTES / (1024 * 1024);
        let multiplier = crate::recognize::TRACT_WORKING_SET_MULTIPLIER;
        assert!(src.contains(&format!("at most {workers})")));
        assert!(src.contains(&format!("{budget_mib} MiB inflight budget")));
        assert!(src.contains(&format!("multiplier of {multiplier}.")));
        assert!(src.contains("logits are counted twice as conservative headroom"));
        assert!(!src.contains("to_vec"));
    }

    #[test]
    fn default_config_matches_upstream_constants() {
        let cfg = OronoConfig::default();
        assert!((cfg.det_score_threshold - 0.85).abs() < f32::EPSILON);
        assert_eq!(cfg.det_min_area, 8);
        assert_eq!(cfg.max_batch_size, 32);
        assert!(cfg.verify_sha256);
        assert_eq!(cfg.intra_threads, None);
        assert_eq!(cfg.detector_threads, None);
        assert!(!cfg.exclude_ruby_lines);
        assert!(!cfg.exact_frame_width);
        assert_eq!(cfg.page_memory_budget_bytes, None);
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn validate_rejects_non_finite_and_out_of_range_thresholds() {
        for bad in [-0.001, 1.001, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let cfg = OronoConfig {
                det_score_threshold: bad,
                ..OronoConfig::default()
            };
            assert!(matches!(cfg.validate(), Err(OronoError::InvalidConfig(_))));
        }
    }

    #[test]
    fn validate_accepts_threshold_endpoints() {
        for ok in [0.0, 1.0] {
            let cfg = OronoConfig {
                det_score_threshold: ok,
                ..OronoConfig::default()
            };
            assert!(cfg.validate().is_ok());
        }
    }

    #[test]
    fn validate_rejects_zero_limits() {
        let cases = [
            OronoConfig {
                det_min_area: 0,
                ..OronoConfig::default()
            },
            OronoConfig {
                max_batch_size: 0,
                ..OronoConfig::default()
            },
            OronoConfig {
                intra_threads: Some(0),
                ..OronoConfig::default()
            },
            OronoConfig {
                detector_threads: Some(0),
                ..OronoConfig::default()
            },
            OronoConfig {
                page_memory_budget_bytes: Some(0),
                ..OronoConfig::default()
            },
        ];
        for cfg in cases {
            assert!(matches!(cfg.validate(), Err(OronoError::InvalidConfig(_))));
        }
    }
}
