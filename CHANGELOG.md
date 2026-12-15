# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- **Shared engine (`OronoOcr: Send + Sync`)**: a single `OronoOcr` can be shared across threads. New `&self` methods `recognize_shared`, `detect_shared`, and `recognize_detected_shared` run concurrently; the existing `&mut self` methods delegate to them, so existing callers are unchanged. With the default configuration (no fixed-shape recognizer plans), concurrent pages infer independently and share the detector's thread pool; with `plan_cache_capacity: Some(n)` (n > 0), recognizer calls stay serialized by an internal mutex, and capacity 0 takes no lock. On an Apple M1, 2 concurrent pages processed 4.113 pages/s vs 3.006 serial (+36.8%) on the 10-page synthetic set and 2.050 vs 1.273 (+61.1%) on the 16-page drill set, with identical text; peak RSS rose from 370.0 to 519.6 MiB on synthetic (the duplicated-engine 2-way run used 579.5 MiB). All 46 evaluated pages matched serial output on text and per-orientation line counts, including with `plan_cache_capacity: Some(4)`. The default single-page path stayed within noise (page median +0.6%). The `ort` backend keeps its serialized behavior via an internal mutex wrapper. See `docs/eval/2026-12-15-perf-round2-results.md` (PBI-76).
- **`OronoConfig::detector_threads` / `with_detector_threads` (tract only)**: sets the detector's private thread-pool size. `None` (the default) keeps the previous automatic setting, the host's available parallelism clamped to 1..=4; `Some(n)` uses exactly `n` threads (`1` runs single-threaded without a pool), and values above the host core count are allowed. `Some(0)` and combining it with `RuntimeKind::Ort` are rejected as `InvalidConfig` (the `ort` backend takes `intra_threads`). On an Apple M1, 8 threads shortened detection by 7.4% and whole-page time by 6.4% on the synthetic set, with identical output. `eval_bench` gained `--detector-threads <N>`.

### Changed

- **Faster detection (tract)**: each of the detector's six DyReLU-style activations now computes its matmul as four per-group matmuls instead of slicing a stride-4 reshape, which removes 24 one-megaelement `Slice` copies per page. Detection median is -25% to -27% and the page median -6% to -21% depending on how much recognition the page needs. Logits are bit-identical and recognized text matched on all 46 evaluated pages. See `docs/adr/0004-detector-inference-tuning.md`.
- **Faster recognition with the default (symbolic) plan (tract)**: the recognizer's `Max(x, 0)` (ReLU) nodes are rewritten to a unary op, because tract cannot pick its fast by-scalar kernel for symbolic dimensions. Recognition median is -20% to -25% with no change in load time or peak RSS. Logits are bit-identical for the symbolic plan and for fixed-shape plans (`plan_cache_capacity: Some(n)`), and recognized text matched on all 46 evaluated pages. See `docs/adr/0005-recognizer-plan-cache-option.md`.
- **Faster `OronoOcr` construction (tract)**: the detector and both recognizers are now parsed and optimized on separate threads, and with the default `plan_cache_capacity` (`0`) the recognizers' symbolic plans are built during loading instead of on the first page. Load time is about -34%, and the first page no longer pays for the plans (p95 -6% to -17%). Peak RSS rises by 3% to 12% in the evaluated workloads because the three optimizations run at once. Errors are unchanged: the first failure in detector, vertical, horizontal order is returned, and a panicking loader becomes `BackendInit`.

## [0.2.1] - 2026-12-15

No breaking API changes: `cargo semver-checks` against 0.2.0 passes (208 checks). The default recognizer behavior changed, trading some speed on repeated or dense layouts for much lower memory (see Changed).

### Added

- **`OronoConfig::plan_cache_capacity` / `with_plan_cache_capacity` (tract only)**: sets how many fixed-shape recognizer plans are cached in a least-recently-used cache. `None` uses the built-in default, which is now `0` (see Changed). `Some(32)` restores the 0.2.0 behavior. Combining `Some(_)` with `RuntimeKind::Ort` is rejected as `InvalidConfig`. See `docs/adr/0005-recognizer-plan-cache-option.md`.
- `eval_bench` example: `--plan-cache-capacity <N>`, `--det-score-threshold <F>`, and `--det-min-area <N>`. Default detection thresholds are unchanged. Raising them removes ruby (furigana) lines on the synthetic set, but it also drops short body lines such as question and page numbers (see `docs/eval/2026-12-15-tuning-round.md` §7).

### Changed

- **Combined effect of the changes below** (0.2.0 vs this release, default config, warm, interleaved A/B on macOS arm64):
  - Page median: -67% on the synthetic set, -66% on 32-line pages, -25% on 127-line pages.
  - Load time: about -37% to -41%.
  - Peak RSS: -57% on the synthetic set, -11% on 32-line pages, -22% on 127-line pages.
  - Recognized text was identical on every evaluated page.
  - See `docs/eval/2026-12-15-tuning-round.md` §9.1.
- **Memory-first recognizer default (tract)**: with `plan_cache_capacity: None`, no fixed-shape recognizer plan is cached any more. Every request runs on one shape-generic plan per orientation. 0.2.0 cached up to 32 fixed-shape plans of roughly 20 MiB each. Compared with a 32-plan cache in this release:
  - Peak RSS: -60% on the synthetic set, -47% on 16 drill pages.
  - Recognition is slower when the same shapes repeat (+38% on the synthetic set when every shape was already cached) and on dense pages (page median +39% on 127-line pages). It is faster when each page is processed once (synthetic page median -3.5%).
  - Recognized text matched on all 56 evaluated pages. Horizontal logits can differ between the two plan kinds, so identical output is not guaranteed.
  - Call `with_plan_cache_capacity(Some(32))` to restore the 0.2.0 behavior for throughput-oriented workloads.
  - See `docs/adr/0005-recognizer-plan-cache-option.md` and `docs/eval/2026-12-15-tuning-round.md` §9.
- **Faster tract detector (same output)**: the Koume detector graph now replaces `ReduceMax` over a length-2 axis with an element-wise `Max` of two slices (tract evaluated the reduction with one kernel call per output element, about 100 ms per node, six nodes per page). The detector plan also runs on a private pool of up to 4 threads (`tract-linalg` `multithread-mm`, pure-Rust `rayon`). tract's process-wide default executor is not touched. Detector logits are bit-identical to the previous single-threaded plan (real-model `#[ignore]` test), and recognized text matched on every evaluated page. Measured with `scripts/bench_ab.py` (release, macOS arm64, 8 cores, interleaved A/B, medians of 3 rounds) on the 10-page synthetic set: page median 1362 ms -> 423 ms (-69%), detection 1293 ms -> 349 ms. Peak RSS of the benchmark process rose 692 MiB -> 735 MiB (+6%); the multi-threading-only candidate did not change RSS, so the increase is attributed to the slice intermediates (not separately measured). See `docs/adr/0004-detector-inference-tuning.md` and `docs/eval/2026-12-15-tuning-round.md`.
- **Faster tract model loading**: each recognizer ONNX file is parsed once (was twice), and the shape-generic recognizer plan is built on first use instead of at load time. `OronoOcr::from_dir` on the synthetic benchmark went from 774 ms to 455 ms (-41%, same conditions as above); page timings and output are unchanged. A shape-generic plan that fails to build now surfaces as `OronoError::Inference` on the request that needs it, instead of `OronoError::BackendInit` at load.
- **Parallel fixed-shape plan builds (tract, non-zero `plan_cache_capacity` only)**: when a page needs two or more recognizer shapes that are not cached yet, their fixed-shape plans are built on the recognizer workers before inference, rather than one at a time on the calling thread. Each shape is built once, and no more plans are built than the cache can hold. On the synthetic set with each page processed once, recognition median went from 130 ms to 110 ms (-15%) and page median from 479 ms to 462 ms (-3.5%). With every shape already cached, all metrics stayed within noise. Recognized text was identical on every evaluated page.

## [0.2.0] - 2026-12-14

### Breaking changes

The list below was derived from `cargo semver-checks --baseline-rev v0.1.2 --release-type patch` (3 lints failed) plus manual review of behavior changes that the tool does not report. Rewrite examples are in the "Migrating from 0.1 to 0.2" section of the crate-level rustdoc (docs.rs).

- **`OronoConfig` is `#[non_exhaustive]`** (`struct_marked_non_exhaustive`). Struct literals and `..OronoConfig::default()` no longer compile downstream. Use `OronoConfig::default().with_runtime(..)`, `.with_det_score_threshold(..)`, `.with_det_min_area(..)`, `.with_max_batch_size(..)`, `.with_verify_sha256(..)` and `.with_intra_threads(..)`.
- **`OronoError` is `#[non_exhaustive]`** (`enum_marked_non_exhaustive`). `match` needs a wildcard arm.
- **`RuntimeKind` is `#[non_exhaustive]`** (`enum_marked_non_exhaustive`). `match` needs a wildcard arm.
- **`OronoError::Io` changed shape** (`enum_tuple_variant_changed_kind`): `Io(std::io::Error)` is now `Io { operation: &'static str, path: PathBuf, source: std::io::Error }`. The display message includes the operation and path.
- **`From<std::io::Error> for OronoError` was removed** as a consequence of the `Io` change; convert explicitly or map into your own error type.
- **`intra_threads = Some(_)` with `RuntimeKind::Tract` is now `OronoError::InvalidConfig`** (previously silently ignored). Not reported by semver-checks.
- **`Debug` for `ModelBytes` prints byte lengths only** (previously the full byte contents). Not reported by semver-checks.
- **Stricter limits and output contract** (not reported by semver-checks): inputs that were previously accepted now return `InputTooLarge`, `BudgetExceeded`, `ModelFormat`, `Io` or `UnexpectedOutputShape`, and short lines may be recognized differently because every request runs at the bucket width. See Changed and Fixed below for the exact limits.

### Added

- `OronoConfig::with_runtime`, `with_det_score_threshold`, `with_det_min_area`, `with_max_batch_size`, `with_verify_sha256`, `with_intra_threads`.

### Changed

- Docs links that pointed at `docs/` (excluded from the published package) are now absolute URLs.
- A unit test keeps the `max_batch_size` rustdoc (worker count, 256 MiB budget, multiplier 6) in sync with the internal constants.
- README version wording now matches `Cargo.toml` and the PBI ledger, and `docs/release-checklist.md` records the sync step for future releases.
- `recognize_detected` rustdoc now lists the error precedence in the implemented order: `InputTooLarge`, degenerate-quad `Inference`, then `BudgetExceeded`.
- **Redirect policy tightened**: the CDN apex is derived from the allowed suffix, and the origin-port exception now also requires the origin scheme (`http://host:9999` no longer legitimizes `https://host:9999`).
- **Projective inversion now checks every output entry**: after the subnormal-determinant guard, `invert_homography` verifies that all nine components are finite. Cancellation in the determinant (for example `det ~ 2e-16` next to a `1e308` cofactor) could still overflow an individual entry to `inf`; a regression test pins that exact input.
- **Plan cache is now LRU (was FIFO)**: hot `(orientation, batch, frames)` plans survive one-off scans. A pure cyclic scan over more keys than the capacity still misses every revisit; the 32-entry capacity, not the eviction policy, is what covers a page. Measured on a synthetic mixed page (debug build, `#[ignore]` real-model test): caching 32 plans raises RSS by roughly 0.4-0.5 GiB (about 13-17 MiB per plan, an upper bound that includes allocator retention). On 28 local real pages (release build, one backend across all pages) the cache filled to 32 entries and RSS grew from about 141 MiB to about 929 MiB (up to about 25 MiB per plan, same caveats), while a single page needed at most 18 distinct keys. See `docs/adr/0002-plan-cache-capacity.md`.
- **Recognizer plan cache holds 32 plans (was 16)**: on synthetic pages, a horizontal-only 31-line page needed 15-16 distinct `(batch, frames)` keys and a mixed horizontal+vertical page needed 32; above capacity the FIFO cache missed on every revisit. The warmup shapes are unchanged. See `docs/adr/0002-plan-cache-capacity.md` for the measurements and what was not measured (other document types and resolutions, exact per-plan breakdown).
- **Single-line chunks now run at the bucket width**: a chunk with one line used to be inferred at the line's own frame count, so short lines could lose trailing characters depending on `max_batch_size` (for example `(5` instead of `(5)`). On the real models, 36 text differences across `workers = 1, 2, 4` and `max_batch_size = 1, 4, 16` on one mixed page dropped to 0. Output may differ from earlier versions for short lines. Measured on three local pages only; see `docs/adr/0003-text-invariance-under-batching.md`.

### Fixed

- **Model download is bounded and keeps real errors**: each asset body is capped at 256 MiB by bytes actually read (not by `Content-Length`), a body shorter or longer than its declared length fails as truncated, asset file names must be a single path component, and a failed rename reports the second attempt's error while never deleting a valid file another process installed.
- **Detector letterbox no longer exceeds its worker budget**: the three colour planes share one worker budget (the total thread count stays within `workers`), and the valid rectangle is documented as a subset of the content rectangle. Detector tensors are unchanged.
- **Download redirects reject userinfo and unsafe authority characters**: an authority containing `@`, `\`, whitespace or control characters is refused, because the host check and the HTTP client's WHATWG parser could otherwise disagree about which host `https://evil.example\@us.cdn.hf.co/x` names.
- **Degenerate quads and non-finite logits are reported per line**: `recognize_detected` returns `OronoError::Inference` naming the original line index, orientation and quad for a quad with a NaN/infinite coordinate or a singular homography (previously such quads produced a fabricated 2-pixel crop), and for non-finite logits found while decoding a line's own steps. Non-finite values in bucket padding steps beyond a line's frames are still ignored.
- **Backend panics and invalid buffer lengths become `OronoError::Inference`**: a panic inside the detector backend, the recognizer batch runner or a single-chunk parallel fast path is caught and reported with its payload summary. A non-contiguous tract view returns an error in debug builds too. Recognizer input validation (`batch >= 1`, `frames >= 1`, exact length) is shared by the tract and ort backends. `expand_detector_logits`, `contour_for_label` and the letterbox builder reject mismatched buffer lengths, and a contour walk cut short by the anti-hang guard is dropped instead of returned as a closed contour.
- **Empty model files are rejected with `OronoError::ModelFormat`**: an empty ONNX file is now reported as `ModelFormat` (new variant, `#[non_exhaustive]` enum) by `from_dir` / `from_bytes` even with `verify_sha256 = false`, instead of surfacing later as `BackendInit`. ONNX has no magic bytes, so only emptiness is checked; non-empty corrupt files still fail at backend initialization.
- **`from_pretrained` reads and hashes cached models once**: it first loads and verifies the cache directly, and only falls back to the downloader when that fails. Previously the downloader hashed every cached file and `from_dir` then read and hashed it again. `from_bytes` no longer copies the model bytes (internal change; the public signature is unchanged, so there is no new entry under Breaking changes).
- **Bounded detector input size**: `detect` / `recognize` now return the new `OronoError::InputTooLarge` for images with a side above 65,535 px or more than 2^27 pixels, checked from the dimensions before any RGB conversion or resampling buffer is allocated. Previously, extreme aspect ratios such as 1x100,000,000 could abort the process on allocation failure. Normal page sizes and detection results are unchanged.
- **`recognize_detected` applies the image-size limit**: oversized images now return `OronoError::InputTooLarge` before the RGB/gray conversion, matching `detect` / `recognize`; an empty line list still returns early without inspecting the image.
- **`OronoOcr::from_dir` bounds file reads**: each of the four assets is checked for being a regular file and for a per-file size limit (64 MiB for the ONNX models, 8 MiB for `vocab.json`) before it is read, so oversized files and FIFOs now fail with `OronoError::Io` instead of exhausting memory or blocking. Symlinks are followed. Models above these limits are now rejected; no API signatures changed.
- **Recognizer input-length validation no longer overflows**: `validate_recognizer_input` uses checked multiplication, so an extreme `frames` value returns `OronoError::Inference` in both debug and release builds instead of panicking (debug) or wrapping into a false `Ok` (release).
- **Projective inversion rejects non-finite results**: `invert_homography` returns `None` when `1 / determinant` is not finite (subnormal determinant), so a degenerate quad is reported instead of warping to bogus coordinates. `is_degenerate` and `rectify_line` now agree on the same quads (tested).
- **Recognizer output-length check cannot overflow**: `members.len() * steps * VOCAB_SIZE` uses checked multiplication and reports `UnexpectedOutputShape` instead of panicking (debug) on an absurd backend `steps`.
- **Row-chunk preprocessing rejects partial rows**: `for_each_row_chunk_mut` returns `OronoError::Inference` when the buffer length is not a multiple of the row length, instead of handing a short row to the callback (which could then index out of bounds).
- **Recognizer output-contract errors name the line**: a `steps` count smaller than a line's frame count reports the original line index, orientation and quad in `UnexpectedOutputShape`; `steps == 0` stays a request-level error with no line (no line can be identified).
- **Download redirects are restricted to the origin and `*.cdn.hf.co`**: the client no longer trusts every `*.hf.co` / `*.huggingface.co` host (or any port on them), matching the hosts actually observed serving the pinned assets (2026-12-14). The origin's own port stays usable for local/test servers; other explicit ports must be 443 (`https`) or 80 (`http`).
- **Stricter recognizer output contract**: the tract backend now selects the recognizer output by its `logits` label (as the detector does) instead of taking the first output, and a failing `output_outlets()` is reported as `BackendInit` with the root cause instead of surfacing as "missing output". Concretizing a recognizer plan now requires both the `batch` and `length` symbols. `recognize_detected` returns `OronoError::UnexpectedOutputShape` when a backend reports `steps == 0` or `steps` smaller than a line's frame count, instead of silently dropping trailing characters; larger `steps` from bucket padding stays valid. The ort backend already selected `logits` by name.
- `recognize_detected` now bounds memory for untrusted line lists: the rectified crops of the whole page are checked against a 256 MiB budget before any crop is allocated, and each recognizer request (packed input plus logits counted twice for the `to_vec` copy) is shrunk or rejected to fit. Over-budget input returns the new `OronoError::BudgetExceeded` instead of allocating.

## [0.1.2] - 2026-12-13

### Changed

- **Internal CPU parallelism without API changes**: detector letterbox/normalization and per-region geometry mapping, line rectification, `tract` recognizer batches, and CTC decoding now use bounded `std::thread::scope` workers. Public types, function signatures, `OronoConfig`, and runtime feature behavior are unchanged; no new dependency was added. Measured on a 20-line synthetic page: recognition median 877.4 ms -> 511.1 ms, page total 5368.6 ms -> 3944.3 ms (-26.5%); synthetic 10-page CER values are unchanged.
- **Recognizer frame bucketing without API changes**: nearby line lengths now share an internal 8-frame input bucket with white padding, while CTC decoding remains limited to each line's original frame prefix. Same-length groups retain parallel splitting; mixed-length groups stay batched. Synthetic 10-page CER values are unchanged (0.00pt difference); measured recognition median 113.4 ms -> 79.2 ms in the final comparison run.
- **Recognizer confidence is not bit-stable on mixed-length pages**: bucketing and single-line exact-frame inference change the model input width, so `recognition_confidence` may differ from v0.1.1 even when decoded text and detection geometry are unchanged (measured maximum `3.84e-2` on synthetic pages; one 7-line mixed page changed only 2 lines). Callers that use fixed confidence thresholds must re-check them.
- **Lower-allocation `tract` tensor conversion**: detector and recognizer inputs now use `Tensor::from_shape` directly instead of copying through an intermediate `Vec`/`ndarray`, and contiguous outputs are flattened with a bulk slice copy. Public API and decoded text are unchanged. Alternating before/after runs showed overall median 1667.8 ms -> 1645.2 ms and recognition median 100.2 ms -> 93.8 ms; peak RSS decreased by about 5 MB and synthetic CER remained identical.
- **Faster CTC confidence calculation**: softmax denominators now use `f32::exp` while accumulation remains `f64`. Decoded text is structurally unchanged (`exp` only affects the confidence, never argmax or CTC collapsing); a 200-step microbenchmark showed about 22% lower decode time, and real-model synthetic pages had a maximum confidence difference of `5.96e-08` across 92 lines (bounded by four ULP of `f32` in the equivalence tests).
- **Recognizer peak-memory characteristics measured and documented**: on synthetic long-line pages (all lines bucketed to 32 frames), logits residency (`batch × steps × 8708 × 4 B`) is retained until the whole page is decoded, so it does not depend on the worker count, while the concurrent `tract` working set does. Peak RSS went from about 309 MB (1 line/page) to 451 MB (32 lines, 4 workers) and 1.18 GB (127 lines, 4 workers); forcing serial recognizer execution gave 536 MB and 596 MB respectively. The documented estimation formula is therefore a lower bound. `OronoConfig::max_batch_size` now documents the memory trade-off; behavior is unchanged.
- **Bounded recognizer concurrency without API changes**: concurrent recognizer requests are now capped by an internal 256 MiB budget and a working-set multiplier of 6: `inflight = min(parallelism, budget / estimated_request_bytes)`, where the estimate covers packed input, logits and `tract`'s working set. Batch composition, padding width, decoded text and confidence are unchanged. On synthetic long-line pages, the 127-line page peak RSS fell from 1.18 GB to 597 MB (close to serial), while 32-line and 1-line pages stayed within measurement noise.

### Fixed

- **Inconsistent crop buffers return errors**: `append_padded_crop` now validates `crop.data.len() == frames * 16 * 64` and rejects a bucket narrower than the crop with `OronoError::Inference` instead of risking an out-of-range slice panic. Normal output is unchanged.
- **Non-finite logits are rejected**: CTC decoding now returns `OronoError::Inference` when a logit row contains `NaN` or `±Infinity`, instead of silently dropping characters or reporting a zero confidence. Finite real-model output is unchanged (synthetic 10-page CER `13.83%`, mixed-page recognition median 62.4 ms).

## [0.1.1] - 2026-12-12

### Fixed

- **Eval doc baseline JSON keys**: `docs/eval/2026-12-12-ppocrv6-comparison.md` §1.3 example now includes the keys actually read by `load_baseline_json` (`engine_name`, `median_ms`) alongside the legacy spellings (`name`, `median_ms_per_page`). With only the legacy keys, the CPU-speed verdict silently stayed `PENDING`.

### Added

- **Real-scan supplement (numbers only)**: `docs/eval/2026-12-12-ppocrv6-comparison.md` §5 records a private-scan comparison (9-page Japanese scan PDF split into 16 single pages, no ground-truth transcription): `tract` median 2156.3 ms/page vs PP-OCRv6 (`medium`) 3216.0 ms/page (**PASS**, 1.49x with differing timing definitions noted), accuracy verdicts **PENDING** awaiting GT transcription. No image or text content is recorded; all local artifacts remain under gitignored `eval-local/`.

## [0.1.0] - 2026-12-12

### Added

- **Public OCR API**: Independent `OronoOcr` entry point (`from_dir`, `from_bytes`, `warmup`, `detect`, `recognize_detected`, `recognize`) and self-contained data types (`Orientation`, `DetectedLine`, `TextLine`, `OronoConfig`, `RuntimeKind`, `ModelBytes`, `OronoError`) without coupling to downstream reading-order engines.
- **Offline Model Loader & Integrity Verification**: Single-read loader for the 4 official Orono Tiny assets (`koume_int8_light.onnx`, `kibinago_v_int8.onnx`, `kibinago_h_int8.onnx`, `vocab.json`, total 21.96 MB) with pinned SHA-256 verification and strict 8,708-entry CTC vocabulary contract validation.
- **Pure-Rust Koume Line Detection Pipeline**: OpenCV-free implementation of `1024x1024` letterbox (`INTER_AREA`-equivalent resampling, white padding, ImageNet normalization, separable affine valid mask), Progressive Scale Expansion (PSE), Moore-neighbor outer contour extraction + Douglas-Peucker approximation, rotating-calipers `minAreaRect`, writing-direction classification, and inverse coordinate mapping.
- **Pure-Rust Kibinago Line Recognition Pipeline**: OpenCV-free BT.601 grayscale conversion, bilinear perspective rectification (`64px` short side, `16px`-aligned long side, white border), `(orientation, frames)` batching (up to `max_batch_size`), and CTC greedy decoding with per-line softmax confidence scoring.
- **Dual Inference Runtimes**:
  - Default pure-Rust backend (`default = ["tract"]`) powered by `tract-onnx` with symbolic/bucketed INT8 QDQ execution and zero native dependencies.
  - Optional native ONNX Runtime backend (`--features ort`) using `ort` (`load-dynamic`) with explicit `ORT_DYLIB_PATH` loading and configurable `intra_threads`.
- **Optional Pure-Rust Model Downloader (`--features download`)**: `OronoOcr::from_pretrained` powered by `ureq` + `rustls` (no OpenSSL or `tokio`), fetching from pinned Hugging Face commit `c099dc2d03286baaf9605e90c12b2843df8b488c` with streaming SHA-256 verification, same-directory `.part` atomic rename, offline cache reuse, and failure cleanup.
- **Evaluation Harness & Benchmarks**: `examples/eval_bench/` CLI (CER, median/p95 latency, detect/recognize breakdown, Pass/Fail judgment table, `--redact-text` privacy default, debug-build warning), `scripts/generate_synthetic_eval.py` (rights-cleared 5-category generator), and `docs/eval/2026-12-12-ppocrv6-comparison.md` (synthetic `--release` measurements and empirical ruby behavior findings).
- **`pdfukei` Integration Guide & Reference Adapter**: `docs/pdfukei-integration.md` and standalone tested `examples/pdfukei_adapter.rs`.
- **Architecture & Legal Hygiene**: `docs/adr/0001-runtime-selection.md`, dual `MIT OR Apache-2.0` licensing, `NOTICE`, `CONTRIBUTING.md`, `SECURITY.md`, and GitHub Actions CI.
