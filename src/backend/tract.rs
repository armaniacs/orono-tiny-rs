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
    detector_input_shape, detector_valid_shape, inference_error, recognizer_shape4,
    require_output_names, tensor_error, validate_detector_inputs, validate_detector_logits,
    validate_recognizer_input, validate_recognizer_logits, DetectorLogits, InferenceBackend,
    LogitsBuffer, RecognizerBatch, RecognizerOutput, DETECTOR_OUTPUT, DETECTOR_OUTPUTS,
    KIBINAGO_FRAME_WIDTH, KOUME_INPUT_SIZE, RECOGNIZER_OUTPUT,
};
use crate::error::OronoError;
use crate::loader::ModelBundle;
use crate::parallel::{default_worker_count, map_ordered};
use crate::types::Orientation;

mod cache;
mod load;
mod rewrite;

use cache::*;
use load::*;

/// Shared-ownership runnable plan (`into_runnable` returns `Arc`-wrapped plans).
type SharedPlan = Arc<TypedRunnableModel>;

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
        validate_detector_inputs(x.len(), valid.len())?;
        let x_tensor = Tensor::from_shape(&detector_input_shape(), x)
            .map_err(|err| tensor_error("koume input", err))?;
        let valid_tensor = Tensor::from_shape(&detector_valid_shape(), valid)
            .map_err(|err| tensor_error("koume mask", err))?;
        let outputs = self
            .detector
            .run(tvec!(x_tensor.into(), valid_tensor.into()))
            .map_err(|err| inference_error("koume", err))?;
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
    let build_tensor =
        || Tensor::from_shape(&shape4, x).map_err(|err| tensor_error("recognizer input", err));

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
        .map_err(|err| inference_error("kibinago", err))?;
    decode_logits(outputs, batch, length)
}

fn orientation_index(vertical: bool) -> usize {
    usize::from(!vertical)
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
            .map_err(|err| tensor_error("koume output", err))?;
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
            .map_err(|err| tensor_error("recognizer output", err))?;
        let data = plain_view_slice(&view)?;
        validate_recognizer_logits(view.shape(), data.len(), batch, length)?
    };
    Ok(RecognizerOutput {
        steps,
        logits: LogitsBuffer::from_tract(value),
    })
}

#[cfg(test)]
mod profile;

#[cfg(test)]
mod tests;
