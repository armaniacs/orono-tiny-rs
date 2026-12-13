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

fn worker_panic(payload: &(dyn std::any::Any + Send)) -> OronoError {
    OronoError::Inference(format!("{WORKER_PANIC_PREFIX}: {}", panic_message(payload)))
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

    let mut results = Vec::with_capacity(items.len());
    for batch in items.chunks(workers) {
        let batch_results = std::thread::scope(|scope| {
            let handles: Vec<_> = batch.iter().map(|item| scope.spawn(|| f(item))).collect();
            handles
                .into_iter()
                .map(|handle| {
                    handle
                        .join()
                        .unwrap_or_else(|payload| Err(worker_panic(payload.as_ref())))
                })
                .collect::<Vec<_>>()
        });
        results.extend(batch_results);
    }
    results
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
        return std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(0, items)))
            .map_err(|payload| worker_panic(payload.as_ref()));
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
}
