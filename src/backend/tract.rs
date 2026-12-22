//! Pure-Rust `tract-onnx` inference backend (default runtime).
//!
//! Loading and execution patterns follow the Phase 0 spike results recorded in
//! `docs/adr/0001-runtime-selection.md`:
//!
//! - Koume detector: pin input facts, keep only the `text_logits` output outlet,
//!   optimize once, and reuse the runnable plan for every page.
//! - Kibinago recognizers: keep the decluttered `TypedModel` base, serve frequent
//!   `(batch, frames)` shapes from a bounded concretized-plan cache built with
//!   `TypedModel::set_symbols`, and fall back to a single native-symbolic plan for
//!   uncached shapes (never call `set_input_fact` on the existing `batch`/`length`
//!   symbols — that fails with `Impossible to unify Sym(batch)`). A cache capacity
//!   of `0` skips concretization so every request runs on the symbolic plan.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::sync::{Mutex, MutexGuard, OnceLock};

use tract_onnx::prelude::*;

use crate::backend::{
    recognizer_shape4, require_output_names, validate_detector_inputs, validate_detector_logits,
    validate_recognizer_input, validate_recognizer_logits, DetectorLogits, InferenceBackend,
    LogitsBuffer, RecognizerBatch, RecognizerOutput, DETECTOR_OUTPUT, DETECTOR_OUTPUTS,
    KIBINAGO_FRAME_WIDTH, KOUME_INPUT_SIZE, RECOGNIZER_OUTPUT,
};
use crate::error::OronoError;
use crate::loader::ModelBundle;
use crate::parallel::{default_worker_count, map_ordered};
use crate::types::Orientation;

mod rewrite;

/// Cache key for concretized recognizer plans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PlanKey {
    vertical: bool,
    batch: usize,
    frames: usize,
}

/// Bounded LRU cache for concretized recognizer plans.
///
/// Recency decides eviction so a long-running process serving many distinct
/// `(batch, frames)` shapes cannot grow memory without limit, while shapes that
/// keep being used survive one-off scans. A pure cyclic scan over more keys than
/// the capacity still misses every revisit; the capacity has to cover the
/// working set for that pattern (see `docs/adr/0002-plan-cache-capacity.md`).
struct BoundedCache<K: Eq + Hash + Copy, V> {
    map: HashMap<K, V>,
    /// Front is the least recently used key, back the most recently used.
    order: VecDeque<K>,
    capacity: usize,
}

impl<K: Eq + Hash + Copy, V> BoundedCache<K, V> {
    fn new(capacity: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    /// Moves `key` to the most-recently-used end. Linear over at most
    /// `capacity` entries (32 in production), so no second index is needed.
    fn touch(&mut self, key: &K) {
        if let Some(position) = self.order.iter().position(|entry| entry == key) {
            self.order.remove(position);
            self.order.push_back(*key);
        }
    }

    /// Membership check that leaves recency untouched.
    fn contains(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    fn get(&mut self, key: &K) -> Option<&V> {
        if self.map.contains_key(key) {
            self.touch(key);
            self.map.get(key)
        } else {
            None
        }
    }

    /// Inserts only when `key` is absent.
    ///
    /// An existing key keeps its value and only has its recency refreshed; this
    /// is defensive because `concretized_plan` inserts after a miss. Callers
    /// must not rely on this method to overwrite a cached plan.
    fn insert_if_absent(&mut self, key: K, value: V) {
        if self.map.contains_key(&key) {
            self.touch(&key);
            return;
        }
        while self.map.len() >= self.capacity {
            match self.order.pop_front() {
                Some(least_recent) => {
                    self.map.remove(&least_recent);
                }
                None => break,
            }
        }
        self.order.push_back(key);
        self.map.insert(key, value);
    }

    fn len(&self) -> usize {
        self.map.len()
    }
}

/// Number of new plans that can be inserted without evicting cached entries.
fn prebuild_slots(cached: usize, capacity: usize) -> usize {
    capacity.saturating_sub(cached)
}

/// Minimum number of missing plans worth building ahead of inference.
///
/// A single plan would be optimized on a worker thread only to be awaited
/// immediately, so prebuilding starts at two plans.
const MIN_PREBUILD_PLANS: usize = 2;

/// Selects the plan keys to prebuild for `batches`.
///
/// Requests that fail [`validate_recognizer_input`] are skipped here; the
/// serial path reports their errors. Keeps the first occurrence of every
/// distinct key that `contains` reports as not cached, truncates to the cache's
/// remaining capacity (so prebuilding never evicts a plan this call still
/// needs), and returns nothing below [`MIN_PREBUILD_PLANS`] keys.
fn select_prebuild_keys(
    batches: &[RecognizerBatch],
    cached_len: usize,
    capacity: usize,
    contains: impl Fn(&PlanKey) -> bool,
) -> Vec<PlanKey> {
    let mut missing: Vec<PlanKey> = Vec::new();
    for request in batches {
        if validate_recognizer_input(request.batch, request.frames, request.input.len()).is_err() {
            continue;
        }
        let key = PlanKey {
            vertical: request.orientation == Orientation::Vertical,
            batch: request.batch,
            frames: request.frames,
        };
        if !contains(&key) && !missing.contains(&key) {
            missing.push(key);
        }
    }
    missing.truncate(prebuild_slots(cached_len, capacity));
    if missing.len() < MIN_PREBUILD_PLANS {
        return Vec::new();
    }
    missing
}

/// Shared-ownership runnable plan (`into_runnable` returns `Arc`-wrapped plans).
type SharedPlan = Arc<TypedRunnableModel>;

/// Builds the plan cache only when concretized plans are enabled, so the
/// default symbolic path never takes a lock.
fn plan_cache_for(capacity: usize) -> Option<Mutex<BoundedCache<PlanKey, SharedPlan>>> {
    if capacity == 0 {
        None
    } else {
        Some(Mutex::new(BoundedCache::new(capacity)))
    }
}

/// Pure-Rust inference backend built on `tract-onnx`.
pub(crate) struct TractBackend {
    detector: SharedPlan,
    recognizer_base: [TypedModel; 2],
    /// Native-symbolic plans, used for every request when `plan_cache_capacity`
    /// is `0` and otherwise only for shapes whose concretized plan cannot be
    /// built or run (PBI-61 probed 1000 shapes without a failure). Built on
    /// first use so loading does not pay for optimizing them.
    recognizer_fallback: [OnceLock<Result<SharedPlan, String>>; 2],
    /// Concretized plan cache; `None` when `plan_cache_capacity` is `0`, so the
    /// default symbolic path never takes a lock.
    ///
    /// With `Some(_)`, the mutex is held across the whole recognizer call
    /// (including inference), serializing concurrent pages as before the
    /// shared-engine API existed.
    plans: Option<Mutex<BoundedCache<PlanKey, SharedPlan>>>,
    /// `0` disables concretized plans entirely (`OronoConfig::plan_cache_capacity`).
    plan_cache_capacity: usize,
    /// Test seam: lets real-model tests vary the worker count, which otherwise
    /// follows the host CPU count and cannot be pinned.
    recognizer_workers: Option<usize>,
    #[cfg(test)]
    plan_stats: Mutex<PlanCacheStats>,
}

/// Plan cache hit/miss record, kept out of release builds so the hot path
/// carries no bookkeeping.
#[cfg(test)]
#[derive(Debug, Default, Clone)]
struct PlanCacheStats {
    hits: usize,
    misses: usize,
    hit_keys: Vec<PlanKey>,
    miss_keys: Vec<PlanKey>,
}

impl TractBackend {
    /// Test helper: [`TractBackend::from_bundle_with_threads`] with the default
    /// detector thread setting.
    #[cfg(test)]
    pub(crate) fn from_bundle(
        bundle: &ModelBundle,
        plan_cache_capacity: usize,
    ) -> Result<Self, OronoError> {
        Self::from_bundle_with_threads(bundle, plan_cache_capacity, None)
    }

    /// Parses and optimizes all three models from an already verified bundle.
    ///
    /// `plan_cache_capacity` bounds the concretized recognizer plans; `0` runs
    /// every recognizer request on the native-symbolic plan instead.
    /// `detector_threads` overrides the detector pool size (`None` keeps the
    /// automatic 1..=4 clamp).
    pub(crate) fn from_bundle_with_threads(
        bundle: &ModelBundle,
        plan_cache_capacity: usize,
        detector_threads: Option<usize>,
    ) -> Result<Self, OronoError> {
        let recognizer_fallback = [OnceLock::new(), OnceLock::new()];
        // With no fixed-shape plans every request runs on the symbolic plan, so
        // building it while the other models load takes it off the first page.
        let eager_fallback = plan_cache_capacity == 0;
        let load_recognizer_for = |bytes: &[u8], tag: &str, cell: &OnceLock<_>| {
            let base = load_recognizer(bytes, tag)?;
            if eager_fallback {
                // A build failure stays in the cell and is reported on use.
                let _ = fallback_plan(&base, cell);
            }
            Ok(base)
        };
        let parallel =
            std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get) > 1;
        let (detector, base_v, base_h) = load_models(
            parallel,
            || load_detector(&bundle.detector_onnx, detector_threads),
            || {
                load_recognizer_for(
                    &bundle.recognizer_vertical_onnx,
                    "kibinago_v",
                    &recognizer_fallback[0],
                )
            },
            || {
                load_recognizer_for(
                    &bundle.recognizer_horizontal_onnx,
                    "kibinago_h",
                    &recognizer_fallback[1],
                )
            },
        )?;
        let plans = plan_cache_for(plan_cache_capacity);
        Ok(Self {
            detector,
            recognizer_base: [base_v, base_h],
            recognizer_fallback,
            plans,
            plan_cache_capacity,
            recognizer_workers: None,
            #[cfg(test)]
            plan_stats: Mutex::new(PlanCacheStats::default()),
        })
    }

    /// Locks the concretized plan cache, recovering from a poisoned mutex so a
    /// panicking page does not take the shared engine down with it.
    fn lock_plans(
        plans: &Mutex<BoundedCache<PlanKey, SharedPlan>>,
    ) -> MutexGuard<'_, BoundedCache<PlanKey, SharedPlan>> {
        plans
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Runs `f` while holding the plan cache lock when the cache is enabled.
    ///
    /// Capacity `0` has no cache and takes no lock.
    fn with_plan_cache<R>(
        plans: &Option<Mutex<BoundedCache<PlanKey, SharedPlan>>>,
        f: impl FnOnce(Option<&mut BoundedCache<PlanKey, SharedPlan>>) -> R,
    ) -> R {
        match plans {
            Some(plans) => {
                let mut cache = Self::lock_plans(plans);
                f(Some(&mut cache))
            }
            None => f(None),
        }
    }

    #[cfg(test)]
    fn record_hit(&self, key: PlanKey) {
        let mut stats = self
            .plan_stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        stats.hits += 1;
        stats.hit_keys.push(key);
    }

    #[cfg(test)]
    fn record_miss(&self, key: PlanKey) {
        let mut stats = self
            .plan_stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        stats.misses += 1;
        stats.miss_keys.push(key);
    }

    #[cfg(test)]
    fn plan_stats_snapshot(&self) -> PlanCacheStats {
        self.plan_stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    #[cfg(test)]
    fn reset_plan_stats(&self) {
        *self
            .plan_stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = PlanCacheStats::default();
    }

    #[cfg(test)]
    fn plan_cache_len(&self) -> usize {
        self.plans
            .as_ref()
            .map_or(0, |plans| Self::lock_plans(plans).len())
    }

    #[cfg(test)]
    fn prebuild_missing_plans_for_test(&self, batches: &[RecognizerBatch]) -> Vec<PlanKey> {
        match &self.plans {
            Some(plans) if self.plan_cache_capacity > 0 => {
                let mut cache = Self::lock_plans(plans);
                self.prebuild_missing_plans(&mut cache, batches)
            }
            _ => Vec::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_recognizer_workers(&mut self, workers: Option<usize>) {
        self.recognizer_workers = workers;
    }

    /// Returns the cached concretized plan for `(vertical, batch, frames)`,
    /// building and caching it on a miss.
    fn concretized_plan(
        &self,
        cache: &mut BoundedCache<PlanKey, SharedPlan>,
        vertical: bool,
        batch: usize,
        frames: usize,
    ) -> Result<(), OronoError> {
        let key = PlanKey {
            vertical,
            batch,
            frames,
        };
        if cache.get(&key).is_some() {
            #[cfg(test)]
            self.record_hit(key);
            return Ok(());
        }
        #[cfg(test)]
        self.record_miss(key);
        let plan = concretize(
            &self.recognizer_base[orientation_index(vertical)],
            batch,
            frames,
        )?;
        cache.insert_if_absent(key, plan);
        Ok(())
    }

    /// Concretizes, on the worker threads, every plan that `batches` needs and
    /// the cache lacks, returning the keys it inserted.
    ///
    /// Without this, each miss is optimized on the calling thread before any
    /// inference starts, so a page with several new shapes pays for them one
    /// after another. The selection rules (dedup, remaining capacity, minimum
    /// count) live in [`select_prebuild_keys`]. Keys beyond the remaining cache
    /// capacity (capacity minus the current cache length) are left to the
    /// serial path: building them here would evict plans this same call still
    /// needs.
    fn prebuild_missing_plans(
        &self,
        cache: &mut BoundedCache<PlanKey, SharedPlan>,
        batches: &[RecognizerBatch],
    ) -> Vec<PlanKey> {
        let missing = select_prebuild_keys(batches, cache.len(), self.plan_cache_capacity, |key| {
            cache.contains(key)
        });
        if missing.is_empty() {
            return Vec::new();
        }
        let bases = &self.recognizer_base;
        let built = map_ordered(&missing, self.recognizer_parallelism(), |key| {
            concretize(
                &bases[orientation_index(key.vertical)],
                key.batch,
                key.frames,
            )
        });
        let mut inserted = Vec::new();
        for (key, plan) in missing.into_iter().zip(built) {
            // A failed build is retried by the serial path, which then falls
            // back to the symbolic plan exactly as before.
            if let Ok(plan) = plan {
                #[cfg(test)]
                self.record_miss(key);
                cache.insert_if_absent(key, plan);
                inserted.push(key);
            }
        }
        inserted
    }

    fn cached_recognizer_plan(
        &self,
        cache: &mut BoundedCache<PlanKey, SharedPlan>,
        vertical: bool,
        batch: usize,
        frames: usize,
    ) -> Option<SharedPlan> {
        let key = PlanKey {
            vertical,
            batch,
            frames,
        };
        let _ = self.concretized_plan(cache, vertical, batch, frames);
        cache.get(&key).cloned()
    }
}

impl InferenceBackend for TractBackend {
    fn run_detector(&self, x: &[f32], valid: &[bool]) -> Result<DetectorLogits, OronoError> {
        let size = KOUME_INPUT_SIZE;
        validate_detector_inputs(x.len(), valid.len())?;
        let x_tensor = Tensor::from_shape(&[1, 3, size, size], x)
            .map_err(|err| OronoError::Inference(format!("invalid koume input shape: {err}")))?;
        let valid_tensor = Tensor::from_shape(&[1, size, size], valid)
            .map_err(|err| OronoError::Inference(format!("invalid koume mask shape: {err}")))?;
        let outputs = self
            .detector
            .run(tvec!(x_tensor.into(), valid_tensor.into()))
            .map_err(|err| OronoError::Inference(format!("koume inference failed: {err:?}")))?;
        let value = outputs
            .into_iter()
            .next()
            .ok_or_else(|| OronoError::Inference("koume returned no outputs".to_string()))?;
        detector_logits_from_value(value)
    }

    fn run_recognizer(
        &self,
        orientation: Orientation,
        batch: usize,
        frames: usize,
        x: &[f32],
    ) -> Result<RecognizerOutput, OronoError> {
        let vertical = orientation == Orientation::Vertical;
        let index = orientation_index(vertical);
        let (base, cell) = (
            &self.recognizer_base[index],
            &self.recognizer_fallback[index],
        );
        // The guard stays alive through inference so cached runs stay
        // serialized across threads; capacity 0 takes no lock.
        Self::with_plan_cache(&self.plans, |cache| {
            let plan = match cache {
                Some(cache) if validate_recognizer_input(batch, frames, x.len()).is_ok() => {
                    self.cached_recognizer_plan(cache, vertical, batch, frames)
                }
                _ => None,
            };
            run_recognizer_with_plans(
                plan,
                || fallback_plan(base, cell),
                orientation,
                batch,
                frames,
                x,
            )
        })
    }

    fn recognizer_parallelism(&self) -> usize {
        self.recognizer_workers.unwrap_or_else(default_worker_count)
    }

    fn run_recognizer_batches(
        &self,
        batches: Vec<RecognizerBatch>,
    ) -> Vec<Result<RecognizerOutput, OronoError>> {
        Self::with_plan_cache(&self.plans, |cache| {
            self.run_recognizer_batches_inner(cache, batches)
        })
    }
}

impl TractBackend {
    fn run_recognizer_batches_inner(
        &self,
        mut cache: Option<&mut BoundedCache<PlanKey, SharedPlan>>,
        batches: Vec<RecognizerBatch>,
    ) -> Vec<Result<RecognizerOutput, OronoError>> {
        // The first lookup of a prebuilt key was already counted as its miss.
        let mut prebuilt = match cache.as_deref_mut() {
            Some(cache) => self.prebuild_missing_plans(cache, &batches),
            None => Vec::new(),
        };
        let mut prepared: Vec<Option<SharedPlan>> = Vec::with_capacity(batches.len());
        for request in &batches {
            if validate_recognizer_input(request.batch, request.frames, request.input.len())
                .is_err()
            {
                prepared.push(None);
                continue;
            }
            let Some(cache) = cache.as_deref_mut() else {
                prepared.push(None);
                continue;
            };
            let vertical = request.orientation == Orientation::Vertical;
            let key = PlanKey {
                vertical,
                batch: request.batch,
                frames: request.frames,
            };
            if let Some(position) = prebuilt.iter().position(|built| *built == key) {
                prebuilt.swap_remove(position);
                prepared.push(cache.get(&key).cloned());
                continue;
            }
            prepared.push(self.cached_recognizer_plan(
                cache,
                vertical,
                request.batch,
                request.frames,
            ));
        }
        let jobs: Vec<_> = batches.into_iter().zip(prepared).collect();
        let workers = self.recognizer_parallelism();
        let (bases, cells) = (&self.recognizer_base, &self.recognizer_fallback);

        map_ordered(&jobs, workers, |(request, plan)| {
            let index = orientation_index(request.orientation == Orientation::Vertical);
            run_recognizer_with_plans(
                plan.clone(),
                || fallback_plan(&bases[index], &cells[index]),
                request.orientation,
                request.batch,
                request.frames,
                &request.input,
            )
        })
    }
}

/// Runs the three model loads, on separate threads when `parallel`.
///
/// The detector's optimization dominates, so the recognizers load in its shadow.
/// The result is the same as loading serially: when several loads fail, the
/// first failure in detector, vertical, horizontal order is returned, and a
/// panicking loader becomes a `BackendInit` error instead of unwinding.
fn load_models<D, V, H>(
    parallel: bool,
    detector: impl FnOnce() -> Result<D, OronoError> + Send,
    vertical: impl FnOnce() -> Result<V, OronoError> + Send,
    horizontal: impl FnOnce() -> Result<H, OronoError> + Send,
) -> Result<(D, V, H), OronoError>
where
    D: Send,
    V: Send,
    H: Send,
{
    if !parallel {
        return Ok((
            run_loader(detector)?,
            run_loader(vertical)?,
            run_loader(horizontal)?,
        ));
    }
    let joined = std::thread::scope(|scope| {
        let detector = scope.spawn(detector);
        let vertical = scope.spawn(vertical);
        let horizontal = scope.spawn(horizontal);
        (detector.join(), vertical.join(), horizontal.join())
    });
    Ok((
        loader_result(joined.0)?,
        loader_result(joined.1)?,
        loader_result(joined.2)?,
    ))
}

/// Label shared by the serial and parallel loader panic conversions.
const LOADER_PANIC_LABEL: &str = "model loading thread panicked";

/// Converts a loader panic payload into [`OronoError::BackendInit`].
fn loader_panic(payload: &(dyn std::any::Any + Send)) -> OronoError {
    OronoError::BackendInit(crate::parallel::labelled_panic_message(
        LOADER_PANIC_LABEL,
        payload,
    ))
}

/// Runs one loader on the calling thread, turning a panic into `BackendInit`
/// with the same label and payload formatting as the parallel path.
fn run_loader<T>(loader: impl FnOnce() -> Result<T, OronoError>) -> Result<T, OronoError> {
    // AssertUnwindSafe: after a panic the caller propagates the error and
    // discards any partial initialization state; nothing is observed post-panic.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(loader))
        .map_err(|payload| loader_panic(payload.as_ref()))?
}

fn loader_result<T>(result: std::thread::Result<Result<T, OronoError>>) -> Result<T, OronoError> {
    match result {
        Ok(loaded) => loaded,
        Err(payload) => Err(loader_panic(payload.as_ref())),
    }
}

/// Flattens a tract plain view, checking the C-order contract of
/// `to_plain_array_view`.
///
/// In tract 0.23.11, `to_plain_array_view` builds an `ArrayViewD` with
/// `ArrayViewD::from_shape_ptr` (C-order fixed strides) in
/// `tract-data/src/tensor/plain_view.rs`, so `as_slice()` is always `Some`.
/// Re-check this assumption when upgrading tract.
fn plain_view_slice<'a, T>(
    view: &'a tract_ndarray::ArrayViewD<'_, T>,
) -> Result<&'a [T], OronoError> {
    view.as_slice().ok_or_else(|| {
        OronoError::Inference(
            "tract plain view violated the C-order contract; re-check the tract upgrade notes"
                .to_string(),
        )
    })
}

/// Returns the lazily built native-symbolic plan for one orientation.
///
/// Concurrent first callers block on the same `OnceLock`, so the plan is
/// optimized once. A build failure is kept and reported on every later call
/// rather than retried, matching the previous load-time behavior where it
/// failed once.
fn fallback_plan(
    base: &TypedModel,
    cell: &OnceLock<Result<SharedPlan, String>>,
) -> Result<SharedPlan, OronoError> {
    cell.get_or_init(|| {
        base.clone()
            .into_optimized()
            .map_err(|err| format!("failed to optimize fallback plan: {err:?}"))?
            .into_runnable()
            .map_err(|err| format!("failed to build fallback plan: {err:?}"))
    })
    .clone()
    .map_err(OronoError::Inference)
}

fn run_recognizer_with_plans(
    plan: Option<SharedPlan>,
    fallback: impl FnOnce() -> Result<SharedPlan, OronoError>,
    orientation: Orientation,
    batch: usize,
    frames: usize,
    x: &[f32],
) -> Result<RecognizerOutput, OronoError> {
    let length = validate_recognizer_input(batch, frames, x.len())?;
    let shape4 = recognizer_shape4(orientation, batch, length);
    let build_tensor = || {
        Tensor::from_shape(&shape4, x)
            .map_err(|err| OronoError::Inference(format!("invalid recognizer input: {err}")))
    };

    // Prefer the concretized bucket plan; fall back to the native-symbolic
    // single plan when concretization fails for an unusual shape.
    if let Some(plan) = plan {
        let tensor = build_tensor()?;
        if let Ok(outputs) = plan.run(tvec!(tensor.into())) {
            if let Ok(decoded) = decode_logits(outputs, batch, length) {
                return Ok(decoded);
            }
        }
    }
    let tensor = build_tensor()?;
    let outputs = fallback()?
        .run(tvec!(tensor.into()))
        .map_err(|err| OronoError::Inference(format!("kibinago inference failed: {err:?}")))?;
    decode_logits(outputs, batch, length)
}

fn orientation_index(vertical: bool) -> usize {
    usize::from(!vertical)
}

/// Upper bound on the detector's private matmul pool.
///
/// Each `OronoOcr` owns one pool, so callers that run several engines in
/// parallel would oversubscribe cores without a cap.
const DETECTOR_MAX_THREADS: usize = 4;

fn detector_thread_count(available: usize, configured: Option<usize>) -> usize {
    match configured {
        // `OronoConfig::validate` rejects `Some(0)`; clamping here keeps the
        // backend usable when it is constructed directly in tests.
        Some(threads) => threads.max(1),
        None => available.clamp(1, DETECTOR_MAX_THREADS),
    }
}

/// Builds the detector executor, or `None` to stay single-threaded.
///
/// The pool is attached to the detector plan only (`RunOptions::executor`), so
/// tract's process-wide default executor, which library users may rely on for
/// their own models, is never changed.
fn detector_executor(threads: usize) -> Option<tract_linalg::multithread::Executor> {
    if threads <= 1 {
        return None;
    }
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|index| format!("orono-detector-{index}"))
        .build()
        .ok()
        .map(|pool| tract_linalg::multithread::Executor::MultiThread(Arc::new(pool)))
}

/// Loads the Koume detector, keeping only the `text_logits` output outlet.
fn load_detector(bytes: &[u8], detector_threads: Option<usize>) -> Result<SharedPlan, OronoError> {
    let threads = detector_thread_count(
        std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get),
        detector_threads,
    );
    load_detector_with(bytes, detector_executor(threads), true)
}

/// `rewrite_reduces` is only `false` in parity tests that compare against the
/// graph exactly as tract optimizes it.
fn load_detector_with(
    bytes: &[u8],
    executor: Option<tract_linalg::multithread::Executor>,
    rewrite_reduces: bool,
) -> Result<SharedPlan, OronoError> {
    let mut model = tract_onnx::onnx()
        .model_for_read(&mut &bytes[..])
        .map_err(|err| OronoError::BackendInit(format!("failed to parse koume model: {err:?}")))?;
    require_output_names("koume", &output_labels("koume", &model)?, &DETECTOR_OUTPUTS)?;
    model
        .set_input_fact(
            0,
            f32::fact([1, 3, KOUME_INPUT_SIZE, KOUME_INPUT_SIZE]).into(),
        )
        .map_err(|err| OronoError::BackendInit(format!("invalid koume input x: {err:?}")))?;
    model
        .set_input_fact(
            1,
            bool::fact([1, KOUME_INPUT_SIZE, KOUME_INPUT_SIZE]).into(),
        )
        .map_err(|err| OronoError::BackendInit(format!("invalid koume input valid: {err:?}")))?;
    let outlets: Vec<OutletId> = model
        .output_outlets()
        .map_err(|err| OronoError::BackendInit(format!("koume has no outputs: {err:?}")))?
        .to_vec();
    let text_logits = outlets
        .iter()
        .find(|outlet| model.outlet_label(**outlet) == Some(DETECTOR_OUTPUT))
        .copied()
        .ok_or_else(|| {
            OronoError::BackendInit("koume is missing required output \"text_logits\"".to_string())
        })?;
    model.select_output_outlets(&[text_logits]).map_err(|err| {
        OronoError::BackendInit(format!("failed to prune koume outputs: {err:?}"))
    })?;
    // Kernel selection reads the active executor's thread count (Apple matrix
    // policy in tract-linalg), so optimization runs under the same executor
    // the plan will execute with.
    let optimize = || -> TractResult<TypedModel> {
        let mut typed = model.into_typed()?.into_decluttered()?;
        if rewrite_reduces {
            rewrite::split_dyrelu_matmuls(&mut typed)?;
            rewrite_pairwise_max_reduces(&mut typed)?;
        }
        typed.into_optimized()
    };
    let mut optimized = match &executor {
        Some(pool) => tract_linalg::multithread::multithread_tract_scope(pool.clone(), optimize),
        None => optimize(),
    }
    .map_err(|err| OronoError::BackendInit(format!("failed to optimize koume: {err:?}")))?;
    if rewrite_reduces {
        rewrite::reduce_max_axis2(&mut optimized).map_err(|err| {
            OronoError::BackendInit(format!("failed to rewrite koume reduces: {err:?}"))
        })?;
        rewrite::reduce_max_axis3(&mut optimized).map_err(|err| {
            OronoError::BackendInit(format!("failed to rewrite koume axis-3 reduces: {err:?}"))
        })?;
    }
    optimized
        .into_runnable_with_options(&RunOptions {
            executor,
            ..RunOptions::default()
        })
        .map_err(|err| OronoError::BackendInit(format!("failed to build koume plan: {err:?}")))
}

/// Replaces `ReduceMax` over a length-2 axis with an element-wise `Max` of the
/// two slices, returning how many nodes were rewritten.
///
/// tract 0.23 evaluates `Reduce<Max>` by calling a reduction kernel once per
/// output element; with a 2-element axis that per-call overhead dominates (about
/// 100 ms per node on the 1M-output Koume activations, six such nodes per page).
/// The element-wise form is exact: both pick the larger of two f32 values.
fn rewrite_pairwise_max_reduces(model: &mut TypedModel) -> TractResult<usize> {
    use tract_onnx::tract_core::ops::array::Slice;
    use tract_onnx::tract_core::ops::nn::{Reduce, Reducer};

    let mut rewritten = 0;
    let candidates: Vec<usize> = model
        .nodes()
        .iter()
        .filter(|node| {
            node.op_as::<Reduce>().is_some_and(|reduce| {
                reduce.reducer == Reducer::Max
                    && reduce.axes.len() == 1
                    && model.outlet_fact(node.inputs[0]).is_ok_and(|fact| {
                        fact.datum_type == f32::datum_type()
                            && fact.shape[reduce.axes[0]] == 2.to_dim()
                    })
            })
        })
        .map(|node| node.id)
        .collect();
    for id in candidates {
        let node = &model.nodes()[id];
        let axis = node
            .op_as::<Reduce>()
            .map(|reduce| reduce.axes[0])
            .unwrap_or(0);
        let mut patch = TypedModelPatch::default();
        let input = patch.tap_model(model, node.inputs[0])?;
        let low = patch.wire_node(
            format!("{}.pair_lo", node.name),
            Slice::new(axis, 0, 1),
            &[input],
        )?[0];
        let high = patch.wire_node(
            format!("{}.pair_hi", node.name),
            Slice::new(axis, 1, 2),
            &[input],
        )?[0];
        let max = patch.wire_node(
            format!("{}.pair_max", node.name),
            tract_onnx::tract_core::ops::math::max(),
            &[low, high],
        )?[0];
        patch.shunt_outside(model, id.into(), max)?;
        patch.apply(model)?;
        rewritten += 1;
    }
    Ok(rewritten)
}

/// Loads one Kibinago recognizer as a decluttered, still-symbolic model.
///
/// Fixed-shape plans are concretized from it on demand, and the symbolic
/// fallback plan is optimized from a clone of it on first use
/// (`fallback_plan`), so the ONNX bytes are parsed exactly once.
fn load_recognizer(bytes: &[u8], tag: &str) -> Result<TypedModel, OronoError> {
    load_recognizer_with(bytes, tag, true)
}

/// `rewrite` is only `false` in parity tests that compare against the graph
/// exactly as tract declutters it.
fn load_recognizer_with(bytes: &[u8], tag: &str, rewrite: bool) -> Result<TypedModel, OronoError> {
    let fail = |what: &str, err: String| OronoError::BackendInit(format!("{tag}: {what}: {err}"));
    let mut model = tract_onnx::onnx()
        .model_for_read(&mut &bytes[..])
        .map_err(|err| fail("failed to parse model", format!("{err:?}")))?;
    select_output_by_label(&mut model, tag, RECOGNIZER_OUTPUT)?;
    let mut typed = model
        .into_typed()
        .map_err(|err| fail("failed to type model", format!("{err:?}")))?
        .into_decluttered()
        .map_err(|err| fail("failed to declutter model", format!("{err:?}")))?;
    if rewrite {
        rewrite::relu_to_unary(&mut typed)
            .map_err(|err| fail("failed to rewrite relu", format!("{err:?}")))?;
    }
    Ok(typed)
}

/// Builds a concretized plan for one `(batch, frames)` bucket.
fn concretize(base: &TypedModel, batch: usize, frames: usize) -> Result<SharedPlan, OronoError> {
    let length = frames * KIBINAGO_FRAME_WIDTH;
    let mut subs: HashMap<Symbol, TDim> = HashMap::new();
    // Both symbols are required: binding only one would leave the plan
    // partly symbolic and silently unspecialized.
    for (name, value) in [("batch", batch), ("length", length)] {
        let symbol = base.symbols.get(name).ok_or_else(|| {
            OronoError::Inference(format!(
                "recognizer model has no {name:?} symbol to concretize"
            ))
        })?;
        subs.insert(symbol, (value as i64).to_dim());
    }
    base.set_symbols(&subs)
        .map_err(|err| {
            OronoError::Inference(format!("failed to bind recognizer symbols: {err:?}"))
        })?
        .into_optimized()
        .map_err(|err| OronoError::Inference(format!("failed to optimize recognizer: {err:?}")))?
        .into_runnable()
        .map_err(|err| OronoError::Inference(format!("failed to build recognizer plan: {err:?}")))
}

/// Validates detector output shape and data length, moving the owned logits out
/// of the consumed `TValue` without copying the flattened buffer.
fn detector_logits_from_value(value: TValue) -> Result<DetectorLogits, OronoError> {
    {
        let view = value
            .to_plain_array_view::<f32>()
            .map_err(|err| OronoError::Inference(format!("invalid koume output: {err:?}")))?;
        let data = plain_view_slice(&view)?;
        validate_detector_logits(view.shape(), data.len())?;
    }
    Ok(LogitsBuffer::from_tract(value))
}

/// Validates output shape and data length, moving the owned logits out of the
/// consumed `TValue` without copying the flattened buffer.
fn decode_logits(
    outputs: TVec<TValue>,
    batch: usize,
    length: usize,
) -> Result<RecognizerOutput, OronoError> {
    let value = outputs
        .into_iter()
        .next()
        .ok_or_else(|| OronoError::Inference("recognizer returned no outputs".to_string()))?;
    let steps = {
        let view = value
            .to_plain_array_view::<f32>()
            .map_err(|err| OronoError::Inference(format!("invalid recognizer output: {err:?}")))?;
        let data = plain_view_slice(&view)?;
        validate_recognizer_logits(view.shape(), data.len(), batch, length)?
    };
    Ok(RecognizerOutput {
        steps,
        logits: LogitsBuffer::from_tract(value),
    })
}

/// Collects ONNX output names in outlet order for contract validation.
fn output_labels(tag: &str, model: &InferenceModel) -> Result<Vec<String>, OronoError> {
    labels_or_init_error(
        tag,
        model.output_outlets().map(|outlets| {
            outlets
                .iter()
                .filter_map(|outlet| model.outlet_label(*outlet))
                .map(str::to_string)
                .collect()
        }),
    )
}

/// Keeps an outlet-listing failure as the root cause instead of letting it
/// surface later as a misleading "missing output".
fn labels_or_init_error<E: std::fmt::Debug>(
    tag: &str,
    labels: Result<Vec<String>, E>,
) -> Result<Vec<String>, OronoError> {
    labels.map_err(|err| OronoError::BackendInit(format!("{tag}: failed to list outputs: {err:?}")))
}

/// Prunes the model to the single output named `label`, so a custom model that
/// lists other outputs first cannot feed the wrong tensor to the decoder.
fn select_output_by_label(
    model: &mut InferenceModel,
    tag: &str,
    label: &str,
) -> Result<(), OronoError> {
    require_output_names(tag, &output_labels(tag, model)?, &[label])?;
    let outlets = model
        .output_outlets()
        .map_err(|err| OronoError::BackendInit(format!("{tag}: failed to list outputs: {err:?}")))?
        .to_vec();
    let selected = outlets
        .into_iter()
        .find(|outlet| model.outlet_label(*outlet) == Some(label))
        .ok_or_else(|| {
            OronoError::BackendInit(format!("{tag} is missing required output {label:?}"))
        })?;
    model
        .select_output_outlets(&[selected])
        .map_err(|err| OronoError::BackendInit(format!("{tag}: failed to prune outputs: {err:?}")))
}

#[cfg(test)]
mod profile;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{KIBINAGO_SHORT_SIDE, MAX_PLAN_CACHE_ENTRIES, VOCAB_SIZE};
    use std::path::{Path, PathBuf};

    #[test]
    fn plain_view_slice_returns_err_for_non_contiguous_view() {
        let array = tract_ndarray::Array2::<f32>::zeros((2, 3));
        let transposed = array.t();
        let view = transposed.into_dyn();
        assert!(matches!(
            plain_view_slice(&view),
            Err(OronoError::Inference(_))
        ));
    }

    #[test]
    fn owned_extraction_moves_tract_values_into_logits_buffer() {
        let batch = 2usize;
        let frames = 8usize;
        let length = frames * KIBINAGO_FRAME_WIDTH;
        let steps = crate::backend::kibinago_output_steps(length);
        let len = batch * steps * VOCAB_SIZE;
        let mut data: Vec<f32> = (0..len).map(|index| (index % 13) as f32 * 0.25).collect();
        data[len - 1] = -3.0;
        let tensor = Tensor::from_shape(&[batch, steps, VOCAB_SIZE], &data).unwrap();
        let output = decode_logits(tvec!(tensor.into()), batch, length).unwrap();
        assert_eq!(output.steps, steps);
        assert!(matches!(&output.logits, LogitsBuffer::Tract(_)));
        assert_eq!(output.logits.as_slice(), data.as_slice());

        let size = KOUME_INPUT_SIZE;
        let detector_len = 2 * size * size;
        let mut detector_data = vec![0.5f32; detector_len];
        detector_data[detector_len - 1] = -2.0;
        let tensor = Tensor::from_shape(&[1, 2, size, size], &detector_data).unwrap();
        let logits = detector_logits_from_value(tensor.into()).unwrap();
        assert!(matches!(&logits, LogitsBuffer::Tract(_)));
        assert_eq!(logits.as_slice(), detector_data.as_slice());
    }

    #[test]
    fn owned_extraction_preserves_validation_errors() {
        let size = KOUME_INPUT_SIZE;
        let bad_detector =
            Tensor::from_shape(&[1, 1, size, size], &vec![0.0f32; size * size]).unwrap();
        let err = detector_logits_from_value(bad_detector.into()).unwrap_err();
        assert!(matches!(
            err,
            OronoError::Inference(ref message)
                if message
                    == "unexpected koume text_logits shape: expected [1, 2, 1024, 1024], got [1, 1, 1024, 1024]"
        ));

        let bad_recognizer = Tensor::from_shape(
            &[2, 8, VOCAB_SIZE - 1],
            &vec![0.0f32; 2 * 8 * (VOCAB_SIZE - 1)],
        )
        .unwrap();
        let err = decode_logits(tvec!(bad_recognizer.into()), 2, 128).unwrap_err();
        assert!(matches!(
            err,
            OronoError::Inference(ref message)
                if message
                    == "unexpected kibinago logits shape: expected [2, 8, 8708], got [2, 8, 8707]"
        ));

        let err = decode_logits(tvec![], 1, 16).unwrap_err();
        assert!(matches!(
            err,
            OronoError::Inference(ref message) if message == "recognizer returned no outputs"
        ));
    }

    // Contract tests for `Tensor::from_shape`, the one conversion both input
    // builders (`run_detector` / `run_recognizer_with_plans`) use. They pin the
    // assumptions the backend relies on so a tract upgrade that changes them
    // (length validation, zero-sized shapes, datum type) fails here with a
    // name that says what broke, instead of surfacing as a confusing
    // inference error later.
    //
    // The `map_err` to `OronoError::Inference` at the call sites is not
    // exercised here: both call sites validate the flat buffer length before
    // converting, so `from_shape` cannot fail there without a loaded model to
    // drive them. These conversion contracts are the closest testable seam.

    /// Compares the direct slice conversion with the legacy `Array -> Tensor`
    /// path for the f32 and bool shapes the backend actually builds.
    ///
    /// The legacy path also copies into aligned tensor storage
    /// (`Tensor::from_datum`), just like `from_shape` (`from_shape_align` ->
    /// `from_raw_dt_align`), so this is effectively a same-path comparison: it
    /// pins shape and byte layout, not an independent implementation. It is
    /// kept as a regression guard, not as proof that the two paths differ.
    #[test]
    fn tensor_from_shape_matches_legacy_array_bytes() {
        let shape = [2usize, 3, 4, 5];
        let data: Vec<f32> = (0..shape.iter().product::<usize>())
            .map(|index| index as f32 * 0.25 - 3.0)
            .collect();
        let legacy = tract_ndarray::Array4::from_shape_vec(shape, data.clone())
            .unwrap()
            .into_tensor();
        let direct = Tensor::from_shape(&shape, &data).unwrap();
        assert_eq!(direct.shape(), legacy.shape());
        assert_eq!(direct.as_bytes(), legacy.as_bytes());

        let mask_shape = [1usize, 8, 8];
        let mask = [true, false].repeat(32);
        let legacy_mask = tract_ndarray::Array3::from_shape_vec(mask_shape, mask.clone())
            .unwrap()
            .into_tensor();
        let direct_mask = Tensor::from_shape(&mask_shape, &mask).unwrap();
        assert_eq!(direct_mask.shape(), legacy_mask.shape());
        assert_eq!(direct_mask.as_bytes(), legacy_mask.as_bytes());
    }

    /// A slice whose length differs from the shape product must be rejected,
    /// never truncated or read past the end. This is the contract the input
    /// builders depend on when they hand over flat buffers.
    #[test]
    fn tensor_from_shape_rejects_data_length_mismatch() {
        let shape = [2usize, 3, 4, 5];
        let expected = shape.iter().product::<usize>();
        for len in [0, expected - 1, expected + 1] {
            assert!(
                Tensor::from_shape(&shape, &vec![0.5f32; len]).is_err(),
                "shape {shape:?} must reject {len} f32 elements (expected {expected})"
            );
        }

        // The detector mask is bool, so cover that element type too.
        let mask_shape = [1usize, 8, 8];
        let mask_expected = mask_shape.iter().product::<usize>();
        for len in [mask_expected - 1, mask_expected + 1] {
            assert!(
                Tensor::from_shape(&mask_shape, &vec![true; len]).is_err(),
                "mask shape {mask_shape:?} must reject {len} bool elements (expected {mask_expected})"
            );
        }
    }

    /// Shape entries may be zero as long as the data is empty: the conversion
    /// succeeds and the plain view exposes an empty contiguous slice. This is
    /// the premise the empty-tensor branch of `to_plain_array_view` relies on.
    #[test]
    fn tensor_from_shape_accepts_zero_element_shapes() {
        let tensor = Tensor::from_shape(&[0usize, 3], &[] as &[f32]).unwrap();
        assert_eq!(tensor.shape(), &[0, 3][..]);
        assert!(tensor.as_bytes().is_empty());
        let view = tensor.to_plain_array_view::<f32>().unwrap();
        assert_eq!(view.shape(), &[0, 3][..]);
        assert_eq!(view.as_slice(), Some(&[] as &[f32]));

        // A zero dimension must not bypass the length check.
        assert!(Tensor::from_shape(&[0usize, 3], &[1.0f32]).is_err());
    }

    /// The datum type comes from the element type, not from the shape: the
    /// same shape converts as f32 or bool depending on the slice passed.
    /// Callers must therefore pass the dtype the model expects; a "dtype
    /// mismatch" cannot be an `Err` from `from_shape` alone.
    #[test]
    fn tensor_from_shape_dtype_follows_element_type() {
        let floats = Tensor::from_shape(&[2usize], &[1.0f32, 2.0]).unwrap();
        let masks = Tensor::from_shape(&[2usize], &[true, false]).unwrap();
        assert_eq!(floats.datum_type(), f32::datum_type());
        assert_eq!(masks.datum_type(), bool::datum_type());
        assert_eq!(floats.as_bytes().len(), 2 * std::mem::size_of::<f32>());
        assert_eq!(masks.as_bytes().len(), 2 * std::mem::size_of::<bool>());
    }

    #[test]
    fn plan_cache_evicts_the_least_recently_used() {
        let mut cache: BoundedCache<u32, u32> = BoundedCache::new(2);
        assert!(cache.get(&1).is_none());

        cache.insert_if_absent(1, 10);
        cache.insert_if_absent(2, 20);
        assert_eq!(cache.get(&1), Some(&10));
        assert_eq!(cache.get(&2), Some(&20));
        assert_eq!(cache.len(), 2);

        // An existing key keeps the original value but refreshes recency, so 2
        // becomes the eviction candidate.
        cache.insert_if_absent(1, 99);
        assert_eq!(cache.get(&1), Some(&10));

        cache.insert_if_absent(3, 30);
        assert_eq!(cache.len(), 2);
        assert!(cache.get(&2).is_none());
        assert_eq!(cache.get(&1), Some(&10));
        assert_eq!(cache.get(&3), Some(&30));
    }

    #[test]
    fn prebuild_slots_use_only_remaining_cache_capacity() {
        for (cached, capacity, expected) in [
            (0, 0, 0),
            (0, 1, 1),
            (0, 2, 2),
            (1, 2, 1),
            (2, 2, 0),
            (3, 2, 0),
            (3, 4, 1),
        ] {
            assert_eq!(
                prebuild_slots(cached, capacity),
                expected,
                "cached={cached} capacity={capacity}"
            );
        }
    }

    #[test]
    fn select_prebuild_keys_applies_dedup_capacity_and_threshold() {
        let v18 = || zero_batch(Orientation::Vertical, 1, 8);
        let v28 = || zero_batch(Orientation::Vertical, 2, 8);
        let h116 = || zero_batch(Orientation::Horizontal, 1, 16);
        let h216 = || zero_batch(Orientation::Horizontal, 2, 16);
        let h316 = || zero_batch(Orientation::Horizontal, 3, 16);
        let invalid = || RecognizerBatch {
            orientation: Orientation::Horizontal,
            batch: 1,
            frames: 1,
            input: vec![0.0; 3],
        };
        let key = |orientation, batch, frames| PlanKey {
            vertical: orientation == Orientation::Vertical,
            batch,
            frames,
        };
        let v18_key = key(Orientation::Vertical, 1, 8);
        let v28_key = key(Orientation::Vertical, 2, 8);
        let h116_key = key(Orientation::Horizontal, 1, 16);

        type PrebuildCase = (
            &'static str,
            Vec<RecognizerBatch>,
            usize,
            usize,
            Vec<PlanKey>,
            Vec<PlanKey>,
        );
        let cases: [PrebuildCase; 12] = [
            ("no requests", vec![], 0, 4, vec![], vec![]),
            (
                "one missing plan stays on the serial path",
                vec![v18()],
                0,
                4,
                vec![],
                vec![],
            ),
            (
                "two missing plans are prebuilt",
                vec![v18(), v28()],
                0,
                4,
                vec![],
                vec![v18_key, v28_key],
            ),
            (
                "duplicate requests count once",
                vec![v18(), v18(), v28()],
                0,
                4,
                vec![],
                vec![v18_key, v28_key],
            ),
            (
                "cached keys are skipped",
                vec![v18(), v28(), h116()],
                1,
                4,
                vec![v18_key],
                vec![v28_key, h116_key],
            ),
            (
                "invalid shapes are skipped",
                vec![invalid(), v18(), v28()],
                0,
                4,
                vec![],
                vec![v18_key, v28_key],
            ),
            (
                "invalid shapes alone select nothing",
                vec![invalid()],
                0,
                4,
                vec![],
                vec![],
            ),
            (
                "capacity zero selects nothing",
                vec![v18(), v28()],
                0,
                0,
                vec![],
                vec![],
            ),
            (
                "full cache selects nothing",
                vec![v18(), v28()],
                2,
                2,
                vec![v18_key, v28_key],
                vec![],
            ),
            (
                "one remaining slot is below the threshold",
                vec![v18(), v28()],
                1,
                2,
                vec![h116_key],
                vec![],
            ),
            (
                "remaining slots truncate in first-seen order",
                vec![h116(), h216(), h316()],
                0,
                2,
                vec![],
                vec![h116_key, key(Orientation::Horizontal, 2, 16)],
            ),
            (
                "cached length above capacity saturates",
                vec![v18(), v28()],
                5,
                2,
                vec![],
                vec![],
            ),
        ];
        for (name, batches, cached_len, capacity, cached, expected) in cases {
            assert_eq!(
                select_prebuild_keys(&batches, cached_len, capacity, |key| cached.contains(key)),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn plan_cache_capacity_one_keeps_only_the_latest() {
        let mut cache: BoundedCache<u32, u32> = BoundedCache::new(1);
        cache.insert_if_absent(1, 1);
        cache.insert_if_absent(2, 2);
        assert!(cache.get(&1).is_none());
        assert_eq!(cache.get(&2), Some(&2));
    }

    /// Hot keys re-read between cold inserts: LRU keeps the hot set, while a
    /// FIFO cache of the same capacity evicts key 0 (the oldest insertion).
    #[test]
    fn lru_keeps_hot_keys_that_fifo_would_evict() {
        const TRACE: [u32; 8] = [0, 1, 2, 3, 0, 1, 2, 4];
        let mut cache: BoundedCache<u32, ()> = BoundedCache::new(4);
        for key in TRACE {
            if cache.get(&key).is_none() {
                cache.insert_if_absent(key, ());
            }
        }
        for key in [0u32, 1, 2] {
            assert!(cache.get(&key).is_some(), "hot key {key} was evicted");
        }
        // FIFO reference: insertions 0,1,2,3 fill the cache, 4 evicts 0, so the
        // hot key 0 would be gone. This is why the cache is LRU.
    }

    #[test]
    fn cyclic_scan_over_more_keys_than_capacity_misses_every_revisit_even_with_lru() {
        // A sequential cyclic scan is LRU's worst case: no policy keeps a
        // working set larger than the capacity, so every revisit misses.
        // Capacity must cover the page's key set; policy alone cannot.
        let run = |capacity: usize, keys: u32| {
            let mut cache: BoundedCache<u32, ()> = BoundedCache::new(capacity);
            let mut second_pass_misses = 0;
            for pass in 0..2 {
                for key in 0..keys {
                    if cache.get(&key).is_none() {
                        if pass == 1 {
                            second_pass_misses += 1;
                        }
                        cache.insert_if_absent(key, ());
                    }
                }
            }
            second_pass_misses
        };
        assert_eq!(run(4, 5), 5);
        assert_eq!(run(4, 4), 0);
    }

    #[test]
    fn plan_key_distinguishes_orientation_batch_and_frames() {
        let base = PlanKey {
            vertical: false,
            batch: 2,
            frames: 16,
        };
        let others = [
            PlanKey {
                vertical: true,
                ..base
            },
            PlanKey { batch: 3, ..base },
            PlanKey { frames: 17, ..base },
        ];
        for other in others {
            assert_ne!(base, other);
        }
    }

    #[test]
    fn plan_cache_is_absent_at_capacity_zero() {
        assert!(plan_cache_for(0).is_none());
        assert!(plan_cache_for(1).is_some());
        assert!(plan_cache_for(MAX_PLAN_CACHE_ENTRIES).is_some());
    }

    #[test]
    fn plan_cache_guard_serializes_only_when_enabled() {
        use std::sync::mpsc;
        use std::time::Duration;

        let plans = plan_cache_for(1);
        let plans_ref = &plans;
        let (entered_tx, entered_rx) = mpsc::channel::<&'static str>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let entered_first = entered_tx.clone();
            scope.spawn(move || {
                TractBackend::with_plan_cache(plans_ref, |cache| {
                    assert!(cache.is_some());
                    entered_first.send("first").unwrap();
                    release_rx.recv().unwrap();
                });
            });
            assert_eq!(
                entered_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
                "first"
            );

            let entered_second = entered_tx.clone();
            let (done_tx, done_rx) = mpsc::channel::<()>();
            scope.spawn(move || {
                TractBackend::with_plan_cache(plans_ref, |_| {
                    entered_second.send("second").unwrap();
                });
                done_tx.send(()).unwrap();
            });
            assert!(
                entered_rx.recv_timeout(Duration::from_millis(100)).is_err(),
                "second caller entered while the cache lock was held"
            );
            release_tx.send(()).unwrap();
            assert_eq!(
                entered_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
                "second"
            );
            done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        });

        let none: Option<Mutex<BoundedCache<PlanKey, SharedPlan>>> = None;
        let none_ref = &none;
        let (entered_tx, entered_rx) = mpsc::channel::<u8>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let entered_first = entered_tx.clone();
            scope.spawn(move || {
                TractBackend::with_plan_cache(none_ref, |cache| {
                    assert!(cache.is_none());
                    entered_first.send(1).unwrap();
                    release_rx.recv().unwrap();
                });
            });
            assert_eq!(entered_rx.recv_timeout(Duration::from_secs(5)).unwrap(), 1);
            let entered_second = entered_tx.clone();
            scope.spawn(move || {
                TractBackend::with_plan_cache(none_ref, |_| {
                    entered_second.send(2).unwrap();
                });
            });
            assert_eq!(
                entered_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
                2,
                "second caller must not wait when the cache is disabled"
            );
            release_tx.send(()).unwrap();
        });
    }

    #[test]
    fn plan_cache_capacity_covers_a_mixed_orientation_page() {
        // Measured on synthetic 31-line pages (docs/adr/0002): both orientations
        // together need 32 distinct plans. LRU still misses every revisit beyond
        // capacity, so the capacity (not the policy) has to cover the working set.
        const { assert!(MAX_PLAN_CACHE_ENTRIES >= 32) };
    }

    #[test]
    fn load_detector_rejects_garbage_bytes() {
        let err = load_detector(b"not-an-onnx-model", None).unwrap_err();
        assert!(matches!(err, OronoError::BackendInit(_)));
    }

    #[test]
    fn load_recognizer_rejects_garbage_bytes() {
        let err = load_recognizer(b"not-an-onnx-model", "kibinago_v").unwrap_err();
        assert!(matches!(err, OronoError::BackendInit(_)));
        assert!(err.to_string().contains("kibinago_v"));
    }

    /// Deterministic filler input when no `ORONO_SPIKE_REF_DIR` bins exist.
    fn pseudo_random(len: usize, seed: u64) -> Vec<f32> {
        let mut state = seed | 1;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                ((state >> 11) as f32) / (u64::MAX as f32) - 0.5
            })
            .collect()
    }

    fn read_f32_bin(path: &Path) -> Option<Vec<f32>> {
        let bytes = std::fs::read(path).ok()?;
        if bytes.len() % 4 != 0 {
            return None;
        }
        Some(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|chunk| f32::from_le_bytes(*chunk))
                .collect(),
        )
    }

    fn max_abs_diff(a: &[f32], b: &[f32]) -> Option<f32> {
        if a.len() != b.len() {
            return None;
        }
        Some(
            a.iter()
                .zip(b.iter())
                .map(|(x, y)| (x - y).abs())
                .fold(0.0f32, f32::max),
        )
    }

    fn argmax_match_rate(a: &[f32], b: &[f32], steps: usize, classes: usize) -> Option<f64> {
        if classes == 0 || a.len() < steps * classes || b.len() < steps * classes {
            return None;
        }
        if steps == 0 {
            return Some(1.0);
        }
        let mut matches = 0usize;
        for t in 0..steps {
            let arg = |logits: &[f32]| {
                logits[t * classes..(t + 1) * classes]
                    .iter()
                    .enumerate()
                    .max_by(|(_, x), (_, y)| x.total_cmp(y))
                    .map(|(index, _)| index)
                    .unwrap_or(0)
            };
            if arg(a) == arg(b) {
                matches += 1;
            }
        }
        Some(matches as f64 / steps as f64)
    }

    fn binary_mask_match_rate(a: &[f32], b: &[f32]) -> f64 {
        if a.is_empty() || a.len() != b.len() {
            return 0.0;
        }
        let matches = a
            .iter()
            .zip(b.iter())
            .filter(|(&x, &y)| (x > 0.0) == (y > 0.0))
            .count();
        matches as f64 / a.len() as f64
    }

    fn models_dir() -> PathBuf {
        std::env::var("ORONO_MODELS_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("orono-tiny-models"))
    }

    /// Real-model parity: identical inputs must decode identically to
    /// Python `onnxruntime` reference outputs.
    ///
    /// Requires `ORONO_MODELS_DIR` (defaults to `./orono-tiny-models`,
    /// git-ignored). When `ORONO_SPIKE_REF_DIR` points at reference bins
    /// (little-endian `f32`, spike naming: `koume_x.f32`,
    /// `koume_text_logits_pyort.f32`, `{kib_v,kib_h}_f{frames}_{x,logits_pyort}.f32`),
    /// numerical parity is asserted; otherwise only I/O contract shapes are checked.
    ///
    /// Reference bins can be regenerated with stock `onnxruntime`:
    ///
    /// ```sh
    /// python3 - <<'EOF'
    /// import numpy as np, onnxruntime as ort
    /// rng = np.random.default_rng(20261212)
    /// ko = ort.InferenceSession("orono-tiny-models/koume_int8_light.onnx",
    ///                           providers=["CPUExecutionProvider"])
    /// x = rng.standard_normal((1,3,1024,1024), dtype=np.float32)
    /// valid = np.ones((1,1024,1024), dtype=bool)
    /// tl = ko.run(["text_logits"], {"x": x, "valid": valid})[0]
    /// x.astype('<f4').tofile("koume_x.f32")
    /// tl.astype('<f4').tofile("koume_text_logits_pyort.f32")
    /// EOF
    /// ```
    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn real_models_match_onnxruntime_reference_outputs() {
        let dir = models_dir();
        assert!(
            dir.exists(),
            "models directory not found: {} (set ORONO_MODELS_DIR)",
            dir.display()
        );
        let ref_dir = std::env::var("ORONO_SPIKE_REF_DIR").ok().map(PathBuf::from);

        let bundle =
            ModelBundle::from_dir(&dir, true).expect("verified bundle must load from models dir");
        let backend = TractBackend::from_bundle(&bundle, MAX_PLAN_CACHE_ENTRIES)
            .expect("tract backend must build");

        // Koume detector parity.
        let size = KOUME_INPUT_SIZE;
        let koume_x = ref_dir
            .as_ref()
            .and_then(|dir| read_f32_bin(&dir.join("koume_x.f32")))
            .unwrap_or_else(|| vec![0.0; 3 * size * size]);
        let koume_valid = vec![true; size * size];
        let text_logits = backend
            .run_detector(&koume_x, &koume_valid)
            .expect("koume run must succeed");
        assert_eq!(text_logits.len(), 2 * size * size);
        if let Some(expected) = ref_dir
            .as_ref()
            .and_then(|dir| read_f32_bin(&dir.join("koume_text_logits_pyort.f32")))
        {
            let diff = max_abs_diff(&text_logits, &expected).expect("lengths must agree");
            let mask = binary_mask_match_rate(&text_logits, &expected);
            println!("koume max_abs_diff={diff:.4} mask_match={mask:.6}");
            // Noise input stresses borderline logits, so the mask bound is
            // looser than the 99.9998% measured on natural pages in the Phase 0
            // spike (ADR 0001 §3.2). A wiring bug (wrong output, wrong layout)
            // would collapse the mask toward ~50% and blow up `diff`.
            assert!(
                diff < 1.0,
                "koume logits diverge from onnxruntime: max_abs_diff={diff:.4}"
            );
            assert!(
                mask >= 0.999,
                "koume binarized mask must match onnxruntime (>= 99.9%), got {mask:.6}"
            );
        }

        // Kibinago recognizer parity across orientations and frame buckets.
        for (tag, vertical) in [("kib_v", true), ("kib_h", false)] {
            for frames in [4usize, 8, 16, 32] {
                let length = frames * KIBINAGO_FRAME_WIDTH;
                let input = ref_dir
                    .as_ref()
                    .and_then(|dir| read_f32_bin(&dir.join(format!("{tag}_f{frames}_x.f32"))))
                    .unwrap_or_else(|| {
                        pseudo_random(
                            length * KIBINAGO_SHORT_SIDE,
                            0x9E37_79B9 + frames as u64 + vertical as u64,
                        )
                    });
                let orientation = if vertical {
                    Orientation::Vertical
                } else {
                    Orientation::Horizontal
                };
                let output = backend
                    .run_recognizer(orientation, 1, frames, &input)
                    .expect("kibinago run must succeed");
                let (steps, logits) = (output.steps, output.logits);
                assert_eq!(steps, frames, "{tag} frames={frames}");
                assert_eq!(logits.len(), steps * VOCAB_SIZE);
                if let Some(expected) = ref_dir.as_ref().and_then(|dir| {
                    read_f32_bin(&dir.join(format!("{tag}_f{frames}_logits_pyort.f32")))
                }) {
                    let rate = argmax_match_rate(&logits, &expected, steps, VOCAB_SIZE)
                        .expect("lengths must agree");
                    let diff = max_abs_diff(&logits, &expected).expect("lengths must agree");
                    println!(
                        "{tag} frames={frames}: max_abs_diff={diff:.4} argmax_match={rate:.4}"
                    );
                    assert_eq!(
                        rate, 1.0,
                        "{tag} frames={frames}: every frame must agree with onnxruntime"
                    );
                }
            }
        }
    }

    fn varint(mut value: u64, out: &mut Vec<u8>) {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        }
    }

    fn field_bytes(field: u64, payload: &[u8], out: &mut Vec<u8>) {
        varint((field << 3) | 2, out);
        varint(payload.len() as u64, out);
        out.extend_from_slice(payload);
    }

    fn field_varint(field: u64, value: u64, out: &mut Vec<u8>) {
        varint(field << 3, out);
        varint(value, out);
    }

    fn value_info(name: &str) -> Vec<u8> {
        let mut dim = Vec::new();
        field_varint(1, 2, &mut dim);
        let mut shape = Vec::new();
        field_bytes(1, &dim, &mut shape);
        let mut tensor = Vec::new();
        field_varint(1, 1, &mut tensor);
        field_bytes(2, &shape, &mut tensor);
        let mut ty = Vec::new();
        field_bytes(1, &tensor, &mut ty);
        let mut info = Vec::new();
        field_bytes(1, name.as_bytes(), &mut info);
        field_bytes(2, &ty, &mut info);
        info
    }

    fn node(op: &str, input: &str, output: &str) -> Vec<u8> {
        let mut node = Vec::new();
        field_bytes(1, input.as_bytes(), &mut node);
        field_bytes(2, output.as_bytes(), &mut node);
        field_bytes(4, op.as_bytes(), &mut node);
        node
    }

    /// `x: f32[2]` with outputs listed as `[aux = Identity(x), logits = Neg(x)]`.
    fn two_output_model_bytes() -> Vec<u8> {
        let mut graph = Vec::new();
        field_bytes(1, &node("Identity", "x", "aux"), &mut graph);
        field_bytes(1, &node("Neg", "x", "logits"), &mut graph);
        field_bytes(2, b"g", &mut graph);
        field_bytes(11, &value_info("x"), &mut graph);
        field_bytes(12, &value_info("aux"), &mut graph);
        field_bytes(12, &value_info("logits"), &mut graph);
        let mut opset = Vec::new();
        field_varint(2, 13, &mut opset);
        let mut model = Vec::new();
        field_varint(1, 8, &mut model);
        field_bytes(7, &graph, &mut model);
        field_bytes(8, &opset, &mut model);
        model
    }

    fn run_selected(label: &str) -> Result<Vec<f32>, OronoError> {
        let bytes = two_output_model_bytes();
        let mut model = tract_onnx::onnx()
            .model_for_read(&mut &bytes[..])
            .expect("synthetic model parses");
        select_output_by_label(&mut model, "test", label)?;
        let plan = model
            .into_optimized()
            .and_then(|model| model.into_runnable())
            .expect("synthetic model builds");
        let input = Tensor::from_shape(&[2], &[1.0f32, 2.0]).expect("input tensor");
        let outputs = plan.run(tvec!(input.into())).expect("synthetic model runs");
        assert_eq!(outputs.len(), 1);
        let view = outputs[0].to_plain_array_view::<f32>().expect("f32 output");
        Ok(view.iter().copied().collect())
    }

    #[test]
    fn select_output_by_label_uses_named_output_not_first() {
        assert_eq!(run_selected("logits").unwrap(), vec![-1.0, -2.0]);
        assert_eq!(run_selected("aux").unwrap(), vec![1.0, 2.0]);
    }

    #[test]
    fn select_output_by_label_reports_missing_output() {
        let err = run_selected("nope").unwrap_err();
        assert!(matches!(err, OronoError::BackendInit(_)));
        assert!(err.to_string().contains("missing required output"));
    }

    #[test]
    fn labels_or_init_error_preserves_root_cause() {
        let err = labels_or_init_error::<&str>("m", Err("outlets exploded")).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("outlets exploded"), "{message}");
        assert!(!message.contains("missing"), "{message}");
    }

    #[test]
    fn concretize_requires_both_symbols() {
        let bytes = two_output_model_bytes();
        let base = tract_onnx::onnx()
            .model_for_read(&mut &bytes[..])
            .unwrap()
            .into_typed()
            .unwrap()
            .into_decluttered()
            .unwrap();
        assert!(matches!(
            concretize(&base, 1, 1),
            Err(OronoError::Inference(_))
        ));
    }

    #[test]
    fn detector_thread_count_is_clamped_to_one_and_the_cap() {
        for available in [0usize, 1, 3, DETECTOR_MAX_THREADS, 64] {
            assert_eq!(
                detector_thread_count(available, None),
                available.clamp(1, DETECTOR_MAX_THREADS),
                "available={available}"
            );
        }
        // An explicit value bypasses both the cap and the host count; only
        // zero is clamped (it is rejected earlier by OronoConfig::validate).
        for threads in [0usize, 1, 4, 8, 64] {
            assert_eq!(detector_thread_count(8, Some(threads)), threads.max(1));
        }
    }

    #[test]
    fn single_thread_detector_has_no_private_pool() {
        assert!(detector_executor(1).is_none());
        assert!(detector_executor(2).is_some());
    }

    #[test]
    fn pairwise_max_rewrite_matches_reduce_max() {
        use tract_onnx::tract_core::ops::nn::{Reduce, Reducer};

        let build = || -> TypedModel {
            let mut model = TypedModel::default();
            let source = model.add_source("x", f32::fact([3, 4, 2])).unwrap();
            let reduced = model
                .wire_node("reduce", Reduce::new(tvec!(2), Reducer::Max), &[source])
                .unwrap();
            model.select_output_outlets(&reduced).unwrap();
            model
        };
        let input: Vec<f32> = vec![
            1.0,
            -2.0,
            -3.0,
            -1.0,
            0.5,
            0.25,
            f32::MAX,
            f32::MIN,
            -0.0,
            7.0,
            3.0,
            3.0, //
            -5.0,
            -4.0,
            9.0,
            1.0,
            2.0,
            2.5,
            1e-30,
            -1e-30,
            4.0,
            -4.0,
            f32::MIN,
            f32::MIN, //
        ];
        let run = |model: TypedModel| -> Vec<f32> {
            let x = Tensor::from_shape(&[3, 4, 2], &input).unwrap();
            let outputs = model
                .into_optimized()
                .unwrap()
                .into_runnable()
                .unwrap()
                .run(tvec!(x.into()))
                .unwrap();
            assert_eq!(outputs[0].shape(), &[3, 4, 1]);
            let view = outputs[0].to_plain_array_view::<f32>().unwrap();
            plain_view_slice(&view).unwrap().to_vec()
        };

        let mut rewritten = build();
        assert_eq!(rewrite_pairwise_max_reduces(&mut rewritten).unwrap(), 1);
        assert!(rewritten
            .nodes()
            .iter()
            .all(|node| node.op_as::<Reduce>().is_none()));
        let expected = run(build());
        let actual = run(rewritten);
        let bits = |values: &[f32]| values.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&actual), bits(&expected));
    }

    #[test]
    fn pairwise_max_rewrite_skips_other_reductions() {
        use tract_onnx::tract_core::ops::nn::{Reduce, Reducer};

        let mut model = TypedModel::default();
        let source = model.add_source("x", f32::fact([2, 3])).unwrap();
        let wide = model
            .wire_node("wide_max", Reduce::new(tvec!(1), Reducer::Max), &[source])
            .unwrap();
        let sum = model
            .wire_node("pair_sum", Reduce::new(tvec!(0), Reducer::Sum), &[source])
            .unwrap();
        model.select_output_outlets(&[wide[0], sum[0]]).unwrap();
        assert_eq!(rewrite_pairwise_max_reduces(&mut model).unwrap(), 0);
    }

    fn koume_random_inputs() -> (Vec<f32>, Vec<bool>) {
        let size = KOUME_INPUT_SIZE;
        let mut state = 0x2026_1215u64;
        let x = (0..3 * size * size)
            .map(|_| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((state >> 40) as f32 / (1u64 << 24) as f32) * 4.0 - 2.0
            })
            .collect();
        (x, vec![true; size * size])
    }

    fn koume_logits(plan: &SharedPlan, x: &[f32], valid: &[bool]) -> Vec<f32> {
        let size = KOUME_INPUT_SIZE;
        let x_tensor = Tensor::from_shape(&[1, 3, size, size], x).unwrap();
        let valid_tensor = Tensor::from_shape(&[1, size, size], valid).unwrap();
        let outputs = plan
            .run(tvec!(x_tensor.into(), valid_tensor.into()))
            .unwrap();
        let view = outputs[0].to_plain_array_view::<f32>().unwrap();
        plain_view_slice(&view).unwrap().to_vec()
    }

    fn assert_bit_identical(label: &str, a: &[f32], b: &[f32]) {
        assert_eq!(a.len(), b.len());
        let identical = a
            .iter()
            .zip(b)
            .filter(|(p, q)| p.to_bits() == q.to_bits())
            .count();
        let max_diff = a
            .iter()
            .zip(b)
            .map(|(p, q)| (p - q).abs())
            .fold(0.0f32, f32::max);
        eprintln!(
            "{label}: {identical}/{} bit-identical, max |diff| = {max_diff:e}",
            a.len()
        );
        assert_eq!(identical, a.len(), "{label}: max |diff| = {max_diff:e}");
    }

    /// The shipped detector (rewritten graph, private pool) must reproduce the
    /// logits of the graph exactly as tract optimizes it, single-threaded.
    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn real_detector_tuning_keeps_logits_bit_identical() {
        let bundle = ModelBundle::from_dir(&models_dir(), true).expect("set ORONO_MODELS_DIR");
        let (x, valid) = koume_random_inputs();
        let reference = load_detector_with(&bundle.detector_onnx, None, false).unwrap();
        let expected = koume_logits(&reference, &x, &valid);

        let rewritten = load_detector_with(&bundle.detector_onnx, None, true).unwrap();
        assert_bit_identical("rewrite", &koume_logits(&rewritten, &x, &valid), &expected);

        let shipped =
            load_detector_with(&bundle.detector_onnx, detector_executor(4), true).unwrap();
        assert_bit_identical(
            "rewrite + 4 threads",
            &koume_logits(&shipped, &x, &valid),
            &expected,
        );

        for threads in [1usize, 8] {
            let plan = load_detector_with(&bundle.detector_onnx, detector_executor(threads), true)
                .unwrap();
            assert_bit_identical(
                &format!("rewrite + {threads} threads"),
                &koume_logits(&plan, &x, &valid),
                &expected,
            );
        }
    }

    /// Koume has three blocks with two DyReLU activations each; a tract upgrade
    /// that changes the declutter shape must fail here rather than silently
    /// lose the speedup.
    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn real_detector_has_six_splittable_dyrelu_activations() {
        let bundle = ModelBundle::from_dir(&models_dir(), true).expect("set ORONO_MODELS_DIR");
        let mut model = tract_onnx::onnx()
            .model_for_read(&mut &bundle.detector_onnx[..])
            .unwrap();
        let size = KOUME_INPUT_SIZE;
        model
            .set_input_fact(0, f32::fact([1, 3, size, size]).into())
            .unwrap();
        model
            .set_input_fact(1, bool::fact([1, size, size]).into())
            .unwrap();
        let mut typed = model.into_typed().unwrap().into_decluttered().unwrap();
        assert_eq!(rewrite::split_dyrelu_matmuls(&mut typed).unwrap(), 6);
    }

    /// Relu as a unary op must not change a single logit bit, in the symbolic
    /// plan (where it is the speedup) or in fixed-shape plans (which share the
    /// rewritten base).
    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn real_recognizer_relu_rewrite_keeps_logits_bit_identical() {
        let bundle = ModelBundle::from_dir(&models_dir(), true).expect("set ORONO_MODELS_DIR");
        for (vertical, bytes) in [
            (true, &bundle.recognizer_vertical_onnx),
            (false, &bundle.recognizer_horizontal_onnx),
        ] {
            let plain = load_recognizer_with(bytes, "plain", false).unwrap();
            let mut rewritten_model = plain.clone();
            assert_eq!(rewrite::relu_to_unary(&mut rewritten_model).unwrap(), 15);
            let rewritten = load_recognizer_with(bytes, "rewritten", true).unwrap();
            let symbolic = |model: &TypedModel| -> SharedPlan {
                model
                    .clone()
                    .into_optimized()
                    .unwrap()
                    .into_runnable()
                    .unwrap()
            };
            let (plain_symbolic, rewritten_symbolic) = (symbolic(&plain), symbolic(&rewritten));
            for (batch, frames) in [(1usize, 1usize), (1, 32), (3, 16), (4, 40), (8, 24)] {
                let length = frames * KIBINAGO_FRAME_WIDTH;
                let shape = if vertical {
                    [batch, 1, length, KIBINAGO_SHORT_SIDE]
                } else {
                    [batch, 1, KIBINAGO_SHORT_SIDE, length]
                };
                let x: Vec<f32> = pseudo_random(
                    batch * length * KIBINAGO_SHORT_SIDE,
                    (batch * 131 + frames) as u64,
                )
                .into_iter()
                .map(f32::abs)
                .collect();
                let logits = |plan: &SharedPlan| -> Vec<f32> {
                    let out = plan
                        .run(tvec!(Tensor::from_shape(&shape, &x).unwrap().into()))
                        .unwrap();
                    let view = out[0].to_plain_array_view::<f32>().unwrap();
                    plain_view_slice(&view).unwrap().to_vec()
                };
                assert_bit_identical(
                    &format!("symbolic vertical={vertical} b={batch} f={frames}"),
                    &logits(&rewritten_symbolic),
                    &logits(&plain_symbolic),
                );
                assert_bit_identical(
                    &format!("fixed vertical={vertical} b={batch} f={frames}"),
                    &logits(&concretize(&rewritten, batch, frames).unwrap()),
                    &logits(&concretize(&plain, batch, frames).unwrap()),
                );
            }
        }
    }

    fn load_err(tag: &str) -> OronoError {
        OronoError::BackendInit(tag.to_string())
    }

    #[test]
    fn load_models_returns_every_result_in_either_mode() {
        for parallel in [false, true] {
            let (d, v, h) = load_models(parallel, || Ok(1), || Ok("v"), || Ok(2.5)).unwrap();
            assert_eq!((d, v, h), (1, "v", 2.5), "parallel={parallel}");
        }
    }

    #[test]
    fn load_models_reports_the_first_failure_in_detector_vertical_horizontal_order() {
        for parallel in [false, true] {
            let all = load_models(
                parallel,
                || Err::<(), _>(load_err("detector")),
                || Err::<(), _>(load_err("vertical")),
                || Err::<(), _>(load_err("horizontal")),
            );
            assert!(matches!(all, Err(OronoError::BackendInit(m)) if m == "detector"));
            let later = load_models(
                parallel,
                || Ok(()),
                || Err::<(), _>(load_err("vertical")),
                || Err::<(), _>(load_err("horizontal")),
            );
            assert!(matches!(later, Err(OronoError::BackendInit(m)) if m == "vertical"));
            let last = load_models(
                parallel,
                || Ok(()),
                || Ok(()),
                || Err::<(), _>(load_err("horizontal")),
            );
            assert!(matches!(last, Err(OronoError::BackendInit(m)) if m == "horizontal"));
        }
    }

    #[test]
    fn load_models_turns_a_panicking_loader_into_a_backend_error() {
        for parallel in [false, true] {
            let result = load_models(
                parallel,
                || Ok(()),
                || -> Result<(), OronoError> { panic!("boom") },
                || Ok(()),
            );
            match result {
                Err(OronoError::BackendInit(message)) => {
                    assert_eq!(
                        message, "model loading thread panicked: boom",
                        "parallel={parallel}"
                    );
                }
                other => panic!("parallel={parallel}: expected BackendInit, got {other:?}"),
            }
        }
    }

    #[test]
    fn load_models_keeps_first_failure_order_with_mixed_panics_and_errors() {
        for parallel in [false, true] {
            let detector_err = load_models(
                parallel,
                || Err::<(), _>(load_err("detector")),
                || -> Result<(), OronoError> { panic!("vertical panic") },
                || -> Result<(), OronoError> { panic!("horizontal panic") },
            );
            assert!(
                matches!(detector_err, Err(OronoError::BackendInit(ref m)) if m == "detector"),
                "parallel={parallel}: {detector_err:?}"
            );

            let vertical_panic = load_models(
                parallel,
                || Ok(()),
                || -> Result<(), OronoError> { panic!("vertical panic") },
                || Err::<(), _>(load_err("horizontal")),
            );
            assert!(
                matches!(
                    vertical_panic,
                    Err(OronoError::BackendInit(ref m))
                        if m == "model loading thread panicked: vertical panic"
                ),
                "parallel={parallel}: {vertical_panic:?}"
            );
        }
    }

    #[test]
    fn load_models_preserves_non_string_panic_payload_message_in_both_modes() {
        for parallel in [false, true] {
            let result = load_models(
                parallel,
                || Ok(()),
                || Ok(()),
                || -> Result<(), OronoError> { std::panic::panic_any(42u8) },
            );
            match result {
                Err(OronoError::BackendInit(message)) => {
                    assert_eq!(
                        message, "model loading thread panicked: non-string panic payload",
                        "parallel={parallel}"
                    );
                }
                other => panic!("parallel={parallel}: expected BackendInit, got {other:?}"),
            }
        }
    }

    #[test]
    fn garbage_models_fail_with_the_detector_error_first() {
        let mut entries = vec![String::new(), "あ".to_string()];
        entries.extend((2..VOCAB_SIZE).map(|index| format!("v{index}")));
        let json = serde_json::to_vec(&entries).unwrap();
        let bundle = ModelBundle {
            detector_onnx: b"not-an-onnx-model".to_vec().into(),
            recognizer_vertical_onnx: b"not-an-onnx-model".to_vec().into(),
            recognizer_horizontal_onnx: b"not-an-onnx-model".to_vec().into(),
            vocab: crate::vocab::Vocab::from_json_bytes(&json).unwrap(),
        };
        let err = match TractBackend::from_bundle(&bundle, 0) {
            Ok(_) => panic!("garbage bytes must not build a tract backend"),
            Err(err) => err,
        };
        assert!(
            matches!(&err, OronoError::BackendInit(m) if m.contains("koume")),
            "{err:?}"
        );
    }

    /// The symbolic plans are built during `from_bundle` only when no
    /// fixed-shape plan cache exists, so the first page does not pay for them.
    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn symbolic_plans_are_prebuilt_only_without_a_plan_cache() {
        let bundle = ModelBundle::from_dir(&models_dir(), true).expect("set ORONO_MODELS_DIR");
        let none = TractBackend::from_bundle(&bundle, 0).unwrap();
        assert!(none
            .recognizer_fallback
            .iter()
            .all(|cell| cell.get().is_some()));
        let cached = TractBackend::from_bundle(&bundle, 2).unwrap();
        assert!(cached
            .recognizer_fallback
            .iter()
            .all(|cell| cell.get().is_none()));
    }

    #[test]
    fn fallback_plan_is_built_once_and_shared() {
        let mut model = TypedModel::default();
        let source = model.add_source("x", f32::fact([2])).unwrap();
        model.select_output_outlets(&[source]).unwrap();
        let cell = OnceLock::new();
        assert!(cell.get().is_none());

        let first = fallback_plan(&model, &cell).unwrap();
        let second = fallback_plan(&model, &cell).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn fallback_is_only_invoked_without_a_working_plan() {
        let mut model = TypedModel::default();
        let source = model.add_source("x", f32::fact([1])).unwrap();
        model.select_output_outlets(&[source]).unwrap();
        let unused_plan = model.into_runnable().unwrap();
        let x = vec![0.0f32; KIBINAGO_FRAME_WIDTH * KIBINAGO_SHORT_SIDE];

        // An identity plan returns the input, which fails the logits-shape
        // check, so the fallback must be consulted exactly once.
        let mut calls = 0;
        let result = run_recognizer_with_plans(
            Some(unused_plan),
            || {
                calls += 1;
                Err(OronoError::Inference("fallback unavailable".to_string()))
            },
            Orientation::Horizontal,
            1,
            1,
            &x,
        );
        assert!(
            matches!(result, Err(OronoError::Inference(message)) if message == "fallback unavailable")
        );
        assert_eq!(calls, 1);
    }

    /// Loading must not build the symbolic fallback plans, and the lazily
    /// built fallback must decode like the concretized plan for the same shape.
    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn real_fallback_is_lazy_and_matches_concretized_plan() {
        let (backend, _) = real_backend().expect("set ORONO_MODELS_DIR");
        assert!(backend
            .recognizer_fallback
            .iter()
            .all(|cell| cell.get().is_none()));

        for (orientation, vertical) in [
            (Orientation::Vertical, true),
            (Orientation::Horizontal, false),
        ] {
            let index = orientation_index(vertical);
            let (batch, frames) = (2, 8);
            let len = batch * frames * KIBINAGO_FRAME_WIDTH * KIBINAGO_SHORT_SIDE;
            let x: Vec<f32> = (0..len)
                .map(|i| ((i * 7919) % 255) as f32 / 255.0)
                .collect();
            let fixed = concretize(&backend.recognizer_base[index], batch, frames).unwrap();
            let expected = run_recognizer_with_plans(
                Some(fixed),
                || unreachable!(),
                orientation,
                batch,
                frames,
                &x,
            )
            .unwrap();
            let lazy = run_recognizer_with_plans(
                None,
                || {
                    fallback_plan(
                        &backend.recognizer_base[index],
                        &backend.recognizer_fallback[index],
                    )
                },
                orientation,
                batch,
                frames,
                &x,
            )
            .unwrap();
            assert!(backend.recognizer_fallback[index].get().is_some());
            assert_eq!(lazy.steps, expected.steps);
            let max_diff = lazy
                .logits
                .iter()
                .zip(expected.logits.iter())
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            eprintln!("{orientation:?}: fallback vs concretized max |diff| = {max_diff:e}");
            assert!(
                max_diff <= 1e-4,
                "{orientation:?}: max |diff| = {max_diff:e}"
            );
        }
    }

    fn real_backend() -> Option<(TractBackend, crate::vocab::Vocab)> {
        let dir = models_dir();
        if !dir.exists() {
            return None;
        }
        let bundle = ModelBundle::from_dir(&dir, true).ok()?;
        let backend = TractBackend::from_bundle(&bundle, MAX_PLAN_CACHE_ENTRIES).ok()?;
        Some((backend, bundle.vocab))
    }

    /// Synthetic page of `count` horizontal lines whose pixel widths follow a
    /// deterministic spread, so the frame histogram is reproducible without any
    /// real scan.
    fn synthetic_lines(count: usize, orientation: Orientation) -> Vec<crate::types::DetectedLine> {
        let mut state = 0x2026_1213u64;
        (0..count)
            .map(|index| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let long = 120.0 + ((state >> 33) % 1300) as f32;
                let short = 40.0f32;
                let offset = index as f32 * 60.0;
                let quad = if orientation == Orientation::Vertical {
                    [
                        [offset, 0.0],
                        [offset + short, 0.0],
                        [offset + short, long],
                        [offset, long],
                    ]
                } else {
                    [
                        [0.0, offset],
                        [long, offset],
                        [long, offset + short],
                        [0.0, offset + short],
                    ]
                };
                crate::types::DetectedLine {
                    quad,
                    polygon: quad.to_vec(),
                    orientation,
                    detection_score: 0.9,
                }
            })
            .collect()
    }

    fn recognize_synthetic_page(
        backend: &mut TractBackend,
        vocab: &crate::vocab::Vocab,
        lines: &[crate::types::DetectedLine],
    ) {
        let image = image::DynamicImage::new_rgb8(1600, 2000);
        let config = crate::config::OronoConfig::default();
        crate::recognize::recognize_lines(backend, vocab, &image, lines, &config)
            .expect("synthetic page must recognize");
    }

    fn warm_like_engine(backend: &mut TractBackend) {
        for orientation in [Orientation::Vertical, Orientation::Horizontal] {
            for frames in crate::backend::WARMUP_FRAMES {
                let packed = vec![0.0f32; frames * KIBINAGO_FRAME_WIDTH * KIBINAGO_SHORT_SIDE];
                backend
                    .run_recognizer(orientation, 1, frames, &packed)
                    .expect("warmup shape must run");
            }
        }
    }

    fn distinct(keys: &[PlanKey]) -> usize {
        keys.iter().collect::<std::collections::HashSet<_>>().len()
    }

    fn mixed_page() -> Vec<crate::types::DetectedLine> {
        let mut lines = synthetic_lines(31, Orientation::Horizontal);
        lines.extend(synthetic_lines(31, Orientation::Vertical));
        lines
    }

    fn zero_batch(orientation: Orientation, batch: usize, frames: usize) -> RecognizerBatch {
        RecognizerBatch {
            orientation,
            batch,
            frames,
            input: vec![0.0; batch * frames * KIBINAGO_FRAME_WIDTH * KIBINAGO_SHORT_SIDE],
        }
    }

    /// Missing plans are built once per distinct key, cached keys are skipped,
    /// and the hit/miss record matches what the serial path would report.
    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn prebuild_builds_each_missing_key_once() {
        let (backend, _) = real_backend().expect("set ORONO_MODELS_DIR");
        let batches = vec![
            zero_batch(Orientation::Vertical, 1, 8),
            zero_batch(Orientation::Vertical, 1, 8),
            zero_batch(Orientation::Horizontal, 2, 16),
            zero_batch(Orientation::Vertical, 3, 8),
        ];
        let results = backend.run_recognizer_batches(batches);
        assert!(results.iter().all(Result::is_ok));
        let stats = backend.plan_stats_snapshot();
        assert_eq!(stats.misses, 3);
        assert_eq!(distinct(&stats.miss_keys), 3);
        assert_eq!(stats.hits, 1);
        assert_eq!(backend.plan_cache_len(), 3);

        let again = vec![
            zero_batch(Orientation::Horizontal, 2, 16),
            zero_batch(Orientation::Vertical, 3, 8),
        ];
        assert!(backend.prebuild_missing_plans_for_test(&again).is_empty());
    }

    /// Keys beyond the capacity are not prebuilt, so a call never evicts plans
    /// it is about to use.
    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn prebuild_stops_at_the_cache_capacity() {
        let bundle = ModelBundle::from_dir(&models_dir(), true).expect("set ORONO_MODELS_DIR");
        let backend = TractBackend::from_bundle(&bundle, 2).unwrap();
        let batches = vec![
            zero_batch(Orientation::Vertical, 1, 8),
            zero_batch(Orientation::Vertical, 2, 8),
            zero_batch(Orientation::Vertical, 3, 8),
        ];
        assert_eq!(backend.prebuild_missing_plans_for_test(&batches).len(), 2);
        assert_eq!(backend.plan_cache_len(), 2);
    }

    /// With one slot already used, only one slot remains, which is below the
    /// prebuild threshold: nothing is built and the cached plan stays put.
    ///
    /// The selection rules are covered without models by
    /// `select_prebuild_keys_applies_dedup_capacity_and_threshold`; this test
    /// pins the real cache wiring for the partial-cache path.
    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn prebuild_uses_only_remaining_capacity_when_cache_is_partial() {
        let bundle = ModelBundle::from_dir(&models_dir(), true).expect("set ORONO_MODELS_DIR");
        let backend = TractBackend::from_bundle(&bundle, 2).unwrap();
        let first = zero_batch(Orientation::Vertical, 1, 8);
        assert!(backend
            .run_recognizer_batches(vec![first])
            .into_iter()
            .all(|result| result.is_ok()));
        assert_eq!(backend.plan_cache_len(), 1);
        let batches = vec![
            zero_batch(Orientation::Vertical, 2, 8),
            zero_batch(Orientation::Vertical, 3, 8),
        ];
        assert!(backend.prebuild_missing_plans_for_test(&batches).is_empty());
        assert_eq!(backend.plan_cache_len(), 1);
    }

    /// `plan_cache_capacity = 0` must never concretize: a whole mixed page runs
    /// on the two symbolic plans.
    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn zero_plan_cache_capacity_runs_everything_on_symbolic_plans() {
        let bundle = ModelBundle::from_dir(&models_dir(), true).expect("set ORONO_MODELS_DIR");
        let vocab = bundle.vocab.clone();
        let mut backend = TractBackend::from_bundle(&bundle, 0).unwrap();
        recognize_synthetic_page(&mut backend, &vocab, &mixed_page());
        let stats = backend.plan_stats_snapshot();
        assert_eq!(stats.misses + stats.hits, 0);
        assert_eq!(backend.plan_cache_len(), 0);
        assert!(backend
            .recognizer_fallback
            .iter()
            .all(|cell| matches!(cell.get(), Some(Ok(_)))));
    }

    /// Records how far symbolic and concretized plans drift apart on random
    /// input. Logits may differ (observed for horizontal batches > 1), so only
    /// the per-step argmax, which decides the CTC text, is asserted.
    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn symbolic_and_concretized_plans_agree_on_argmax() {
        let (backend, _) = real_backend().expect("set ORONO_MODELS_DIR");
        for (orientation, vertical) in [
            (Orientation::Vertical, true),
            (Orientation::Horizontal, false),
        ] {
            let index = orientation_index(vertical);
            let base = &backend.recognizer_base[index];
            let symbolic = fallback_plan(base, &backend.recognizer_fallback[index]).unwrap();
            for batch in [1usize, 3, 8] {
                for frames in [8usize, 40, 136] {
                    let len = batch * frames * KIBINAGO_FRAME_WIDTH * KIBINAGO_SHORT_SIDE;
                    let mut state = (batch * 1000 + frames) as u64;
                    let x: Vec<f32> = (0..len)
                        .map(|_| {
                            state = state
                                .wrapping_mul(6364136223846793005)
                                .wrapping_add(1442695040888963407);
                            (state >> 40) as f32 / (1u64 << 24) as f32
                        })
                        .collect();
                    let fixed = concretize(base, batch, frames).unwrap();
                    let a = run_recognizer_with_plans(
                        Some(fixed),
                        || unreachable!(),
                        orientation,
                        batch,
                        frames,
                        &x,
                    )
                    .unwrap()
                    .logits;
                    let plan = symbolic.clone();
                    let b = run_recognizer_with_plans(
                        None,
                        || Ok(plan),
                        orientation,
                        batch,
                        frames,
                        &x,
                    )
                    .unwrap()
                    .logits;
                    let argmax = |row: &[f32]| {
                        row.iter()
                            .enumerate()
                            .max_by(|p, q| p.1.total_cmp(q.1))
                            .map(|(i, _)| i)
                    };
                    let mismatches = a
                        .chunks(VOCAB_SIZE)
                        .zip(b.chunks(VOCAB_SIZE))
                        .filter(|(p, q)| argmax(p) != argmax(q))
                        .count();
                    let max_diff = a
                        .iter()
                        .zip(b.iter())
                        .map(|(p, q)| (p - q).abs())
                        .fold(0.0f32, f32::max);
                    eprintln!(
                        "{orientation:?} batch {batch} frames {frames}: max |diff| {max_diff:e}, argmax mismatches {mismatches}"
                    );
                    assert_eq!(
                        mismatches, 0,
                        "{orientation:?} batch {batch} frames {frames}"
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn synthetic_31_line_page_records_plan_keys_and_misses() {
        let (mut backend, vocab) = real_backend().expect("set ORONO_MODELS_DIR");
        backend.set_recognizer_workers(Some(4));
        let lines = synthetic_lines(31, Orientation::Horizontal);
        recognize_synthetic_page(&mut backend, &vocab, &lines);
        let stats = backend.plan_stats_snapshot();
        println!(
            "31 lines: misses={} hits={} distinct_miss_keys={}",
            stats.misses,
            stats.hits,
            distinct(&stats.miss_keys)
        );
        assert!(stats.misses > 0);
        assert_eq!(stats.misses, distinct(&stats.miss_keys));
    }

    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn warmup_keys_are_reused_by_a_page() {
        let (mut backend, vocab) = real_backend().expect("set ORONO_MODELS_DIR");
        backend.set_recognizer_workers(Some(4));
        warm_like_engine(&mut backend);
        let warm_keys = backend.plan_stats_snapshot().miss_keys;
        backend.reset_plan_stats();
        let lines = synthetic_lines(31, Orientation::Horizontal);
        recognize_synthetic_page(&mut backend, &vocab, &lines);
        let hits = backend.plan_stats_snapshot().hit_keys;
        let reused = warm_keys.iter().filter(|key| hits.contains(key)).count();
        println!("warmup keys reused by page: {reused}/{}", warm_keys.len());
        // Batch-1 warmup shapes only match single-line chunks in the 8- or
        // 32-frame bucket, so a low reuse rate is expected on a varied page.
        assert!(reused >= 1, "no warmup key was reused by the page");
    }

    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn second_pass_over_more_keys_than_old_capacity_does_not_thrash() {
        let (mut backend, vocab) = real_backend().expect("set ORONO_MODELS_DIR");
        backend.set_recognizer_workers(Some(4));
        let lines = mixed_page();
        recognize_synthetic_page(&mut backend, &vocab, &lines);
        let first_distinct = distinct(&backend.plan_stats_snapshot().miss_keys);
        assert!(first_distinct > 16, "page must exceed the former 16 slots");
        backend.reset_plan_stats();
        recognize_synthetic_page(&mut backend, &vocab, &lines);
        let pass2_misses = backend.plan_stats_snapshot().misses;
        println!("mixed page: distinct keys={first_distinct}, pass2 misses={pass2_misses}");
        assert_eq!(pass2_misses, 0);
    }

    /// Resident set size of this process in KiB, read from `ps` (macOS/Linux).
    #[cfg(unix)]
    fn rss_kib() -> Option<u64> {
        let pid = std::process::id().to_string();
        let output = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &pid])
            .output()
            .ok()?;
        String::from_utf8_lossy(&output.stdout).trim().parse().ok()
    }

    /// Records, rather than asserts, the resident memory of a full plan cache.
    ///
    /// Transcribe the printed numbers into `docs/adr/0002-plan-cache-capacity.md`.
    /// Caveats: RSS is current (not peak), the allocator may keep freed
    /// buffers, and a debug build inflates code pages, so the per-plan figure
    /// is an upper-bound estimate of the plan data.
    #[cfg(unix)]
    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn plan_cache_resident_memory_is_recorded() {
        let (mut backend, vocab) = real_backend().expect("set ORONO_MODELS_DIR");
        backend.set_recognizer_workers(Some(4));
        let lines = mixed_page();
        let before = rss_kib();
        recognize_synthetic_page(&mut backend, &vocab, &lines);
        let after_first = rss_kib();
        recognize_synthetic_page(&mut backend, &vocab, &lines);
        let after_second = rss_kib();
        let entries = backend.plan_cache_len();
        if let (Some(before), Some(first), Some(second)) = (before, after_first, after_second) {
            let delta = second.saturating_sub(before);
            println!(
                "plan cache: {entries} entries; RSS {before} -> {first} -> {second} KiB; \
                 second-pass delta {delta} KiB; ~{} KiB/plan",
                delta / entries.max(1) as u64
            );
        } else {
            println!("plan cache: {entries} entries; RSS unavailable");
        }
    }

    /// Every probed `(batch, frames)` shape must concretize on the real recognizers.
    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn real_models_concretize_every_probed_shape() {
        let (backend, _) = real_backend().expect("set ORONO_MODELS_DIR");
        let batches = [1usize, 2, 3, 4, 7, 8, 15, 16, 31, 32];
        let frames: Vec<usize> = (1..=16).chain((24..=288).step_by(8)).collect();
        let mut failures = Vec::new();
        let mut probed = 0usize;
        for (index, name) in ["vertical", "horizontal"].iter().enumerate() {
            for &batch in &batches {
                for &frame_count in &frames {
                    probed += 1;
                    if let Err(err) =
                        concretize(&backend.recognizer_base[index], batch, frame_count)
                    {
                        failures.push(format!("{name} batch={batch} frames={frame_count}: {err}"));
                    }
                }
            }
        }
        println!("probed={probed} failures={}", failures.len());
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// Records plan-cache behavior on real pages, one backend over all of them.
    ///
    /// `ORONO_E2E_PAGE_LIST` names a text file with one page image path per
    /// line. Pages are never committed; keep them under `eval-local/`.
    #[cfg(unix)]
    #[test]
    #[ignore = "requires ORONO_MODELS_DIR and ORONO_E2E_PAGE_LIST (one page path per line)"]
    fn real_pages_plan_key_distribution_is_recorded() {
        let list = std::env::var("ORONO_E2E_PAGE_LIST").expect("set ORONO_E2E_PAGE_LIST");
        let pages: Vec<String> = std::fs::read_to_string(&list)
            .expect("page list must be readable")
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect();
        let (mut backend, vocab) = real_backend().expect("set ORONO_MODELS_DIR");
        backend.set_recognizer_workers(Some(4));
        let config = crate::config::OronoConfig::default();
        let rss_start = rss_kib();
        let mut total_hits = 0usize;
        let mut total_misses = 0usize;
        let mut frames_histogram = std::collections::BTreeMap::<(bool, usize), usize>::new();
        let mut max_page_distinct = 0usize;
        for page in &pages {
            let image = image::open(page).expect("page must decode");
            backend.reset_plan_stats();
            let detected = crate::detect::detect_lines(&backend, &image, &config)
                .expect("detection must succeed");
            crate::recognize::recognize_lines(&backend, &vocab, &image, &detected, &config)
                .expect("recognition must succeed");
            let stats = backend.plan_stats_snapshot();
            let keys: Vec<PlanKey> = stats
                .hit_keys
                .iter()
                .chain(&stats.miss_keys)
                .copied()
                .collect();
            for key in &keys {
                *frames_histogram
                    .entry((key.vertical, key.frames))
                    .or_default() += 1;
            }
            max_page_distinct = max_page_distinct.max(distinct(&keys));
            total_hits += stats.hits;
            total_misses += stats.misses;
            println!(
                "{page}: lines={} requests={} distinct_keys={} hits={} misses={}",
                detected.len(),
                keys.len(),
                distinct(&keys),
                stats.hits,
                stats.misses
            );
        }
        let rss_end = rss_kib();
        println!(
            "pages={} hits={total_hits} misses={total_misses} max_distinct_keys_per_page={max_page_distinct} \
             cache_entries={} capacity={MAX_PLAN_CACHE_ENTRIES} RSS {rss_start:?} -> {rss_end:?} KiB",
            pages.len(),
            backend.plan_cache_len()
        );
        for ((vertical, frames), count) in &frames_histogram {
            println!(
                "frames_histogram {} frames={frames} requests={count}",
                if *vertical { "vertical" } else { "horizontal" }
            );
        }
    }
}
