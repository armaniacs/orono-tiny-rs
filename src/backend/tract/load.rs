//! Model and plan loading for the tract backend.

use super::*;

/// Runs the three model loads, on separate threads when `parallel`.
///
/// The detector's optimization dominates, so the recognizers load in its shadow.
/// The result is the same as loading serially: when several loads fail, the
/// first failure in detector, vertical, horizontal order is returned, and a
/// panicking loader becomes a `BackendInit` error instead of unwinding.
pub(crate) fn load_models<D, V, H>(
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
pub(crate) const LOADER_PANIC_LABEL: &str = "model loading thread panicked";

/// Converts a loader panic payload into [`OronoError::BackendInit`].
pub(crate) fn loader_panic(payload: &(dyn std::any::Any + Send)) -> OronoError {
    OronoError::BackendInit(crate::parallel::labelled_panic_message(
        LOADER_PANIC_LABEL,
        payload,
    ))
}

/// Runs one loader on the calling thread, turning a panic into `BackendInit`
/// with the same label and payload formatting as the parallel path.
pub(crate) fn run_loader<T>(
    loader: impl FnOnce() -> Result<T, OronoError>,
) -> Result<T, OronoError> {
    // AssertUnwindSafe: after a panic the caller propagates the error and
    // discards any partial initialization state; nothing is observed post-panic.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(loader))
        .map_err(|payload| loader_panic(payload.as_ref()))?
}

pub(crate) fn loader_result<T>(
    result: std::thread::Result<Result<T, OronoError>>,
) -> Result<T, OronoError> {
    match result {
        Ok(loaded) => loaded,
        Err(payload) => Err(loader_panic(payload.as_ref())),
    }
}

/// Upper bound on the detector's private matmul pool.
///
/// Each `OronoOcr` owns one pool, so callers that run several engines in
/// parallel would oversubscribe cores without a cap.
pub(crate) const DETECTOR_MAX_THREADS: usize = 4;

pub(crate) fn detector_thread_count(available: usize, configured: Option<usize>) -> usize {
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
pub(crate) fn detector_executor(threads: usize) -> Option<tract_linalg::multithread::Executor> {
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
pub(crate) fn load_detector(
    bytes: &[u8],
    detector_threads: Option<usize>,
) -> Result<SharedPlan, OronoError> {
    let threads = detector_thread_count(
        std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get),
        detector_threads,
    );
    load_detector_with(bytes, detector_executor(threads), true)
}

/// `rewrite_reduces` is only `false` in parity tests that compare against the
/// graph exactly as tract optimizes it.
pub(crate) fn load_detector_with(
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
            rewrite::rewrite_pairwise_max_reduces(&mut typed)?;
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
        rewrite::fuse_expand_transpose_bias_relu(&mut optimized).map_err(|err| {
            OronoError::BackendInit(format!(
                "failed to rewrite koume expand activations: {err:?}"
            ))
        })?;
        rewrite::fuse_last_axis_affine(&mut optimized).map_err(|err| {
            OronoError::BackendInit(format!(
                "failed to rewrite koume layer-norm affine pairs: {err:?}"
            ))
        })?;
        rewrite::fuse_where_scalar(&mut optimized).map_err(|err| {
            OronoError::BackendInit(format!("failed to rewrite koume masked selects: {err:?}"))
        })?;
    }
    optimized
        .into_runnable_with_options(&RunOptions {
            executor,
            ..RunOptions::default()
        })
        .map_err(|err| OronoError::BackendInit(format!("failed to build koume plan: {err:?}")))
}
/// Loads one Kibinago recognizer as a decluttered, still-symbolic model.
///
/// Fixed-shape plans are concretized from it on demand, and the symbolic
/// fallback plan is optimized from a clone of it on first use
/// (`fallback_plan`), so the ONNX bytes are parsed exactly once.
pub(crate) fn load_recognizer(bytes: &[u8], tag: &str) -> Result<TypedModel, OronoError> {
    load_recognizer_with(bytes, tag, true)
}

/// `rewrite` is only `false` in parity tests that compare against the graph
/// exactly as tract declutters it.
pub(crate) fn load_recognizer_with(
    bytes: &[u8],
    tag: &str,
    rewrite: bool,
) -> Result<TypedModel, OronoError> {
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
/// Collects ONNX output names in outlet order for contract validation.
pub(crate) fn output_labels(tag: &str, model: &InferenceModel) -> Result<Vec<String>, OronoError> {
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
pub(crate) fn labels_or_init_error<E: std::fmt::Debug>(
    tag: &str,
    labels: Result<Vec<String>, E>,
) -> Result<Vec<String>, OronoError> {
    labels.map_err(|err| OronoError::BackendInit(format!("{tag}: failed to list outputs: {err:?}")))
}

/// Prunes the model to the single output named `label`, so a custom model that
/// lists other outputs first cannot feed the wrong tensor to the decoder.
pub(crate) fn select_output_by_label(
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
