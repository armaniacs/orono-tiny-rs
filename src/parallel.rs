//! Small, bounded standard-library helpers for deterministic internal parallel work.

use crate::error::OronoError;

/// Conservative automatic worker cap shared by CPU-bound preprocessing and inference.
pub(crate) const MAX_WORKERS: usize = 4;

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
        return std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            items.iter().map(&f).collect::<Vec<_>>()
        }))
        .unwrap_or_else(|_| {
            (0..items.len())
                .map(|_| {
                    Err(OronoError::Inference(
                        "parallel worker panicked".to_string(),
                    ))
                })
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
                    handle.join().unwrap_or_else(|_| {
                        Err(OronoError::Inference(
                            "parallel worker panicked".to_string(),
                        ))
                    })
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
        f(0, items);
        return Ok(());
    }

    let panicked = std::thread::scope(|scope| {
        let f = &f;
        let handles: Vec<_> = items
            .chunks_mut(chunk_size)
            .enumerate()
            .map(|(index, chunk)| {
                let offset = index * chunk_size;
                scope.spawn(move || f(offset, chunk))
            })
            .collect();
        let mut panicked = false;
        for handle in handles {
            panicked |= handle.join().is_err();
        }
        panicked
    });
    if panicked {
        Err(OronoError::Inference(
            "parallel worker panicked".to_string(),
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            Err(OronoError::Inference(ref message)) if message == "parallel worker panicked"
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
            matches!(result, Err(OronoError::Inference(ref message)) if message == "parallel worker panicked")
        );
    }
}
