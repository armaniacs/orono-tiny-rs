//! Small, bounded standard-library helpers for deterministic internal parallel work.

use crate::error::OronoError;

/// Conservative automatic worker cap shared by CPU-bound preprocessing and inference.
pub(crate) const MAX_WORKERS: usize = 4;

/// Prefix of every error produced from a panicking parallel worker.
pub(crate) const WORKER_PANIC_PREFIX: &str = "parallel worker panicked";

/// Renders a panic payload; `panic!` payloads are `&str` or `String` in practice.
pub(crate) fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

/// Formats `label: <panic message>` for panic-to-error conversions.
pub(crate) fn labelled_panic_message(label: &str, payload: &(dyn std::any::Any + Send)) -> String {
    format!("{label}: {}", panic_message(payload))
}

/// Converts a panic payload into the standard parallel worker error.
pub(crate) fn worker_panic(payload: &(dyn std::any::Any + Send)) -> OronoError {
    OronoError::Inference(labelled_panic_message(WORKER_PANIC_PREFIX, payload))
}

/// Runs `f`, converting a panic into [`OronoError::Inference`] prefixed with `label`.
pub(crate) fn catch_with<T>(label: &str, f: impl FnOnce() -> T) -> Result<T, OronoError> {
    // AssertUnwindSafe: on panic the caller receives Err and must discard any
    // state the closure may have left partially written (for example backend
    // state or output chunks).
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .map_err(|payload| OronoError::Inference(labelled_panic_message(label, payload.as_ref())))
}

/// Runs a worker closure, converting a panic into the standard worker error.
pub(crate) fn catch_worker<T>(f: impl FnOnce() -> T) -> Result<T, OronoError> {
    catch_with(WORKER_PANIC_PREFIX, f)
}

pub(crate) fn default_worker_count() -> usize {
    std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
        .min(MAX_WORKERS)
}

/// Maps items using at most `workers` scoped threads and preserves input order.
///
/// Worker panics are converted to an inference error so scoped-thread unwinding
/// does not panic the caller's process.
pub(crate) fn map_ordered<T, R, F>(items: &[T], workers: usize, f: F) -> Vec<Result<R, OronoError>>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> Result<R, OronoError> + Sync,
{
    let workers = workers.max(1).min(items.len().max(1));
    if workers == 1 || items.len() <= 1 {
        // AssertUnwindSafe: `items` is only read and `f` is `Fn`; a panic discards
        // the partially collected results, so no inconsistent state is observed.
        return std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            items.iter().map(&f).collect::<Vec<_>>()
        }))
        .unwrap_or_else(|payload| {
            (0..items.len())
                .map(|_| Err(worker_panic(payload.as_ref())))
                .collect()
        });
    }

    // One scope with one thread per contiguous chunk keeps the spawn cost at
    // `workers` for the whole call instead of once per chunk.
    let chunk_size = items.len().div_ceil(workers);
    let chunk_lens: Vec<usize> = items.chunks(chunk_size).map(<[T]>::len).collect();
    let f = &f;
    std::thread::scope(|scope| {
        let handles: Vec<_> = items
            .chunks(chunk_size)
            .map(|batch| {
                scope.spawn(move || {
                    batch
                        .iter()
                        .map(|item| {
                            // Catch per item so one panicking input only fails its
                            // own slot, exactly like the one-thread-per-item path.
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(item)))
                                .unwrap_or_else(|payload| Err(worker_panic(payload.as_ref())))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let mut results = Vec::with_capacity(items.len());
        for (handle, len) in handles.into_iter().zip(chunk_lens) {
            match handle.join() {
                Ok(chunk) => results.extend(chunk),
                Err(payload) => {
                    results.extend((0..len).map(|_| Err(worker_panic(payload.as_ref()))))
                }
            }
        }
        results
    })
}

/// Applies `f` to disjoint mutable chunks, joining every worker before returning.
pub(crate) fn for_each_chunk_mut<T, F>(
    items: &mut [T],
    chunk_size: usize,
    f: F,
) -> Result<(), OronoError>
where
    T: Send,
    F: Fn(usize, &mut [T]) + Sync,
{
    let chunk_size = chunk_size.max(1);
    if items.len() <= chunk_size {
        // AssertUnwindSafe: on panic the caller receives Err and must discard
        // `items`, which may be partially written.
        return catch_worker(|| f(0, items));
    }

    let panics = std::thread::scope(|scope| {
        let f = &f;
        let handles: Vec<_> = items
            .chunks_mut(chunk_size)
            .enumerate()
            .map(|(index, chunk)| {
                let offset = index * chunk_size;
                scope.spawn(move || f(offset, chunk))
            })
            .collect();
        let mut first: Option<OronoError> = None;
        for handle in handles {
            if let Err(payload) = handle.join() {
                first.get_or_insert_with(|| worker_panic(payload.as_ref()));
            }
        }
        first
    });
    panics.map_or(Ok(()), Err)
}

/// Splits `items` into whole rows of `row_len` and runs `f(first_row, rows)` on at
/// most `workers` threads in total; a single worker runs on the calling thread.
///
/// The row count is taken over the whole slice, so rows of several concatenated
/// planes share one budget and the thread count never exceeds `workers`.
///
/// `items.len()` must be a multiple of `row_len` (after the zero guard); a
/// partial trailing row would be handed to `f` as a short row, so it returns
/// [`OronoError::Inference`] instead.
pub(crate) fn for_each_row_chunk_mut<T, F>(
    items: &mut [T],
    row_len: usize,
    workers: usize,
    f: F,
) -> Result<(), OronoError>
where
    T: Send,
    F: Fn(usize, &mut [T]) + Sync,
{
    let row_len = row_len.max(1);
    if !items.len().is_multiple_of(row_len) {
        return Err(OronoError::Inference(format!(
            "row chunk length {} is not a multiple of the row length {row_len}",
            items.len()
        )));
    }
    let rows = items.len() / row_len;
    let rows_per_chunk = rows.div_ceil(workers.max(1)).max(1);
    for_each_chunk_mut(items, rows_per_chunk * row_len, |start, chunk| {
        f(start / row_len, chunk)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::Mutex;

    fn distinct_threads(rows: usize, row_len: usize, workers: usize) -> usize {
        let mut values = vec![0u8; rows * row_len];
        let ids = Mutex::new(HashSet::new());
        for_each_row_chunk_mut(&mut values, row_len, workers, |_, chunk| {
            chunk.fill(1);
            ids.lock().unwrap().insert(std::thread::current().id());
        })
        .unwrap();
        assert!(values.iter().all(|v| *v == 1));
        ids.into_inner().unwrap().len()
    }

    #[test]
    fn row_chunks_never_exceed_worker_count() {
        // 3 * 1024 rows is the three-plane normalization layout.
        for workers in [1usize, 2, 3, 4, 8] {
            for rows in [1usize, 5, 1024, 3 * 1024] {
                let threads = distinct_threads(rows, 7, workers);
                assert!(
                    threads <= workers,
                    "rows={rows} workers={workers}: {threads}"
                );
            }
        }
    }

    #[test]
    fn single_worker_runs_on_the_calling_thread() {
        let caller = std::thread::current().id();
        let mut values = vec![0u8; 3 * 16];
        for_each_row_chunk_mut(&mut values, 4, 1, |first_row, chunk| {
            assert_eq!(first_row, 0);
            assert_eq!(chunk.len(), 3 * 16);
            assert_eq!(std::thread::current().id(), caller);
        })
        .unwrap();
    }

    #[test]
    fn row_chunks_report_global_first_row() {
        let mut values = vec![0usize; 10 * 3];
        for_each_row_chunk_mut(&mut values, 3, 4, |first_row, chunk| {
            for (i, row) in chunk.chunks_mut(3).enumerate() {
                row.fill(first_row + i);
            }
        })
        .unwrap();
        for (row, cells) in values.chunks(3).enumerate() {
            assert!(cells.iter().all(|v| *v == row));
        }
    }

    #[test]
    fn row_chunks_reject_a_partial_row() {
        let mut values = vec![0u8; 10];
        let result = for_each_row_chunk_mut(&mut values, 3, 2, |_, _| {});
        assert!(
            matches!(result, Err(OronoError::Inference(_))),
            "{result:?}"
        );
    }

    #[test]
    fn row_chunks_accept_zero_rows() {
        let mut empty: Vec<u8> = Vec::new();
        assert!(for_each_row_chunk_mut(&mut empty, 3, 4, |_, _| {}).is_ok());
    }

    #[test]
    fn map_ordered_preserves_result_order_and_converts_worker_panics() {
        let inputs = [0usize, 1, 2, 3];
        let results = map_ordered(&inputs, 2, |value| {
            if *value == 1 {
                panic!("simulated worker panic");
            }
            Ok(value * 10)
        });

        assert_eq!(results[0].as_ref().unwrap(), &0);
        assert!(matches!(
            results[1],
            Err(OronoError::Inference(ref message)) if message == "parallel worker panicked: simulated worker panic"
        ));
        assert_eq!(results[2].as_ref().unwrap(), &20);
        assert_eq!(results[3].as_ref().unwrap(), &30);
    }

    #[test]
    fn map_ordered_uses_serial_path_for_one_worker() {
        let inputs = [3usize, 1, 2];
        let results = map_ordered(&inputs, 1, |value| Ok(value * 2));
        let values: Vec<usize> = results.into_iter().map(Result::unwrap).collect();
        assert_eq!(values, [6, 2, 4]);
    }

    #[test]
    fn map_ordered_spawns_at_most_one_thread_per_worker() {
        let inputs: Vec<usize> = (0..128).collect();
        let ids = Mutex::new(HashSet::new());
        let results = map_ordered(&inputs, 4, |value| {
            ids.lock().unwrap().insert(std::thread::current().id());
            Ok(*value * 2)
        });
        assert_eq!(results.len(), inputs.len());
        assert!(results
            .iter()
            .enumerate()
            .all(|(index, result)| matches!(result, Ok(value) if *value == index * 2)));
        let spawned = ids.into_inner().unwrap();
        assert!(
            spawned.len() <= 4,
            "spawned {} threads for 4 workers",
            spawned.len()
        );
    }

    #[test]
    fn for_each_chunk_mut_processes_every_element_once() {
        let mut values = vec![0usize; 37];
        for_each_chunk_mut(&mut values, 10, |offset, chunk| {
            for (index, value) in chunk.iter_mut().enumerate() {
                *value = offset + index;
            }
        })
        .unwrap();
        assert_eq!(values, (0..37).collect::<Vec<_>>());
    }

    #[test]
    fn for_each_chunk_mut_converts_worker_panics() {
        let mut values = vec![0usize; 8];
        let result = for_each_chunk_mut(&mut values, 2, |offset, _| {
            if offset == 2 {
                panic!("simulated worker panic");
            }
        });
        assert!(
            matches!(result, Err(OronoError::Inference(ref message)) if message == "parallel worker panicked: simulated worker panic")
        );
    }

    #[test]
    fn for_each_chunk_mut_converts_single_chunk_fast_path_panics() {
        let mut values = vec![0usize; 4];
        let result = for_each_chunk_mut(&mut values, 8, |_, _| panic!("fast path boom"));
        assert!(matches!(
            result,
            Err(OronoError::Inference(ref message)) if message == "parallel worker panicked: fast path boom"
        ));
    }

    #[test]
    fn panic_message_handles_str_string_and_opaque_payloads() {
        assert_eq!(panic_message(&"literal"), "literal");
        assert_eq!(panic_message(&String::from("owned")), "owned");
        assert_eq!(panic_message(&42u8), "non-string panic payload");
    }

    #[test]
    fn labelled_panic_message_formats_str_string_and_opaque_payloads() {
        assert_eq!(
            labelled_panic_message("model loading thread panicked", &"literal"),
            "model loading thread panicked: literal"
        );
        assert_eq!(
            labelled_panic_message("model loading thread panicked", &String::from("owned")),
            "model loading thread panicked: owned"
        );
        assert_eq!(
            labelled_panic_message("model loading thread panicked", &42u8),
            "model loading thread panicked: non-string panic payload"
        );
    }

    #[test]
    fn catch_with_converts_str_string_and_opaque_payloads() {
        let str_err = catch_with("detector panicked", || -> Result<(), OronoError> {
            panic!("str boom");
        })
        .unwrap_err();
        assert!(matches!(
            str_err,
            OronoError::Inference(ref message) if message == "detector panicked: str boom"
        ));

        let string_err = catch_with("detector panicked", || -> Result<(), OronoError> {
            std::panic::panic_any(String::from("owned boom"));
        })
        .unwrap_err();
        assert!(matches!(
            string_err,
            OronoError::Inference(ref message) if message == "detector panicked: owned boom"
        ));

        let opaque_err = catch_with("detector panicked", || -> Result<(), OronoError> {
            std::panic::panic_any(42u8);
        })
        .unwrap_err();
        assert!(matches!(
            opaque_err,
            OronoError::Inference(ref message)
                if message == "detector panicked: non-string panic payload"
        ));
    }

    #[test]
    fn catch_with_passes_through_non_panicking_values() {
        assert_eq!(catch_with("detector panicked", || 7).unwrap(), 7);
        assert_eq!(
            catch_with("detector panicked", || Ok::<_, OronoError>(9))
                .unwrap()
                .unwrap(),
            9
        );
    }

    #[test]
    fn catch_worker_uses_the_parallel_worker_prefix() {
        let str_err =
            catch_worker(|| -> Result<(), OronoError> { panic!("str boom") }).unwrap_err();
        assert!(matches!(
            str_err,
            OronoError::Inference(ref message)
                if message == "parallel worker panicked: str boom"
        ));

        let string_err = catch_worker(|| -> Result<(), OronoError> {
            std::panic::panic_any(String::from("owned boom"));
        })
        .unwrap_err();
        assert!(matches!(
            string_err,
            OronoError::Inference(ref message)
                if message == "parallel worker panicked: owned boom"
        ));

        let opaque_err = catch_worker(|| -> Result<(), OronoError> {
            std::panic::panic_any(42u8);
        })
        .unwrap_err();
        assert!(matches!(
            opaque_err,
            OronoError::Inference(ref message)
                if message == "parallel worker panicked: non-string panic payload"
        ));
        assert_eq!(
            catch_worker(|| Ok::<_, OronoError>(11)).unwrap().unwrap(),
            11
        );
    }
}
